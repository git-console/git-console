//! Issue writes on GitHub (NEX-425, `ngt_core::issue_writes`).
//!
//! The prepare step reads the issue by repo and number (1 point), then
//! one small query for each name the write needs: a label, a person to
//! assign, the issue it duplicates, the repo it moves to. Every mutation
//! goes through `Client::mutate`: sent once, never retried. A mutation
//! that answers `null` without an error made no change; that is an error
//! too (`write::check_answer`).

use ngt_core::issue_writes::{Ask, Context, DuplicateFacts, IssueFacts, Named, RepoFacts, Step};
use ngt_core::{Error, Result};
use ngt_proto::{Host, IssueState};
use serde::Deserialize;

/// The issue, its repo and the viewer (1 point, live on astral-sh/uv
/// 2026-11-17). `assignedActors` holds bots too (Copilot), as the issue
/// list reads them.
pub const CONTEXT: &str = "query ($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    databaseId id nameWithOwner isPrivate viewerPermission hasIssuesEnabled isArchived
    owner { login }
    issue(number: $number) {
      id number state stateReason updatedAt locked
      labels(first: 100) { totalCount nodes { id name } }
      assignedActors(first: 100) { totalCount nodes { __typename ... on Node { id } ... on Actor { login } } }
    }
  }
}";

/// A label of the repo by its name; `null`: none of that name.
pub const LABEL: &str = "query ($owner: String!, $name: String!, $label: String!) {
  repository(owner: $owner, name: $name) { label(name: $label) { id name } }
}";

/// The people the repo can assign whose login or name holds `$login`:
/// ngt keeps only an exact login. `totalCount` says when the list was
/// cut, so a login not among the first 100 is not known, not refused.
pub const ASSIGNABLE: &str = "query ($owner: String!, $name: String!, $login: String!) {
  repository(owner: $owner, name: $name) { assignableUsers(first: 100, query: $login) { totalCount nodes { id login } } }
}";

/// The issue another one duplicates. A pull request's number is
/// `NOT_FOUND` here.
pub const DUPLICATE: &str = "query ($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { issue(number: $number) { id number repository { nameWithOwner } } }
}";

/// The repo's issue types, for the Triage tab's accept (NEX-424).
pub const TYPES: &str = "query ($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) { issueTypes(first: 25) { nodes { id name isEnabled } } }
}";

/// The repo a transfer goes to.
pub const TARGET: &str = "query ($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    databaseId id nameWithOwner isPrivate viewerPermission hasIssuesEnabled isArchived owner { login }
  }
}";

#[derive(Debug, Deserialize)]
pub struct ContextData {
    viewer: Login,
    repository: Option<GqlRepo>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRepo {
    database_id: Option<u64>,
    id: String,
    name_with_owner: String,
    is_private: bool,
    viewer_permission: Option<String>,
    has_issues_enabled: bool,
    is_archived: bool,
    owner: Login,
    #[serde(default)]
    issue: Option<GqlIssue>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlIssue {
    id: String,
    number: u64,
    state: String,
    state_reason: Option<String>,
    updated_at: String,
    locked: bool,
    labels: Option<List<GqlLabel>>,
    assigned_actors: List<GqlActor>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    total_count: u64,
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct GqlLabel {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct GqlActor {
    id: Option<String>,
    login: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LabelData {
    repository: Option<LabelRepo>,
}

#[derive(Debug, Deserialize)]
struct LabelRepo {
    label: Option<GqlLabel>,
}

#[derive(Debug, Deserialize)]
pub struct UsersData {
    repository: Option<UsersRepo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsersRepo {
    assignable_users: List<GqlUser>,
}

#[derive(Debug, Deserialize)]
struct GqlUser {
    id: String,
    login: String,
}

#[derive(Debug, Deserialize)]
pub struct DuplicateData {
    repository: Option<DuplicateRepo>,
}

#[derive(Debug, Deserialize)]
struct DuplicateRepo {
    issue: Option<GqlDuplicate>,
}

#[derive(Debug, Deserialize)]
struct GqlDuplicate {
    id: String,
    number: u64,
    repository: NameWithOwner,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameWithOwner {
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypesData {
    repository: Option<TypesRepo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TypesRepo {
    issue_types: Option<List<GqlType>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlType {
    id: String,
    name: String,
    is_enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct TargetData {
    repository: Option<GqlRepo>,
}

fn bad(host: &Host, what: &str) -> Error {
    Error::Host {
        host: host.to_string(),
        message: format!("issue write context answer is missing or has an invalid {what}"),
    }
}

fn repo_facts(host: &Host, r: GqlRepo) -> Result<RepoFacts> {
    Ok(RepoFacts {
        db_id: r.database_id.ok_or_else(|| bad(host, "repo ID"))?,
        node_id: r.id,
        full_name: r.name_with_owner,
        owner: r.owner.login,
        is_private: r.is_private,
        viewer_permission: r.viewer_permission,
        has_issues: r.has_issues_enabled,
        archived: r.is_archived,
    })
}

/// The issue and its repo from the context answer. No repo, or no issue
/// of that number (a pull request's, or a transferred issue's old one),
/// is `NotFound`.
pub fn to_context(host: &Host, number: u64, data: ContextData) -> Result<Context> {
    let not_found = || Error::NotFound {
        what: format!(
            "issue #{number} (a pull request's number, a transferred issue's old number, or \
             not visible to this token)"
        ),
    };
    let mut repo = data.repository.ok_or_else(not_found)?;
    let issue = repo.issue.take().ok_or_else(not_found)?;
    let state = IssueState::parse(&issue.state.to_ascii_lowercase())
        .ok_or_else(|| bad(host, "issue state"))?;
    let labels = issue.labels.ok_or_else(|| bad(host, "label list"))?;
    let actors = issue.assigned_actors;
    Ok(Context {
        viewer: data.viewer.login,
        repo: repo_facts(host, repo)?,
        issue: IssueFacts {
            node_id: issue.id,
            number: issue.number,
            state,
            state_reason: issue.state_reason,
            updated_at: issue.updated_at,
            locked: issue.locked,
            labels_total: labels.total_count,
            labels: labels
                .nodes
                .into_iter()
                .flatten()
                .map(|l| Named {
                    id: l.id,
                    name: l.name,
                })
                .collect(),
            assignees_total: actors.total_count,
            assignees: actors
                .nodes
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some(Named {
                        id: a.id?,
                        name: a.login?,
                    })
                })
                .collect(),
        },
        labels: Vec::new(),
        users: Vec::new(),
        users_cut: Vec::new(),
        duplicate: None,
        target: None,
        issue_type: None,
    })
}

/// `owner` and `name` of `owner/name`, checked.
fn owner_name(full_name: &str) -> Result<(&str, &str)> {
    crate::files::checked_name(full_name)?
        .split_once('/')
        .ok_or_else(|| Error::Usage(format!("`{full_name}` is not owner/name")))
}

/// `NotFound` as "none": a name the host does not know.
fn none_if_missing<T>(r: Result<Option<T>>) -> Result<Option<T>> {
    match r {
        Err(Error::NotFound { .. }) => Ok(None),
        other => other,
    }
}

/// The prepare step: the issue, then each name the write needs.
pub async fn context(client: &crate::Client, ask: &Ask) -> Result<Context> {
    let host = client.host();
    let (owner, name) = owner_name(&ask.full_name)?;
    let answer = client
        .graphql::<ContextData>(
            CONTEXT,
            serde_json::json!({ "owner": owner, "name": name, "number": ask.number }),
        )
        .await?;
    let mut ctx = to_context(host, ask.number, answer.data)?;
    for label in &ask.labels {
        let answer = client
            .graphql::<LabelData>(
                LABEL,
                serde_json::json!({ "owner": owner, "name": name, "label": label }),
            )
            .await?;
        let found = answer.data.repository.and_then(|r| r.label).map(|l| Named {
            id: l.id,
            name: l.name,
        });
        ctx.labels.push((label.clone(), found));
    }
    for login in &ask.logins {
        let answer = client
            .graphql::<UsersData>(
                ASSIGNABLE,
                serde_json::json!({ "owner": owner, "name": name, "login": login }),
            )
            .await?;
        let list = answer.data.repository.map(|r| r.assignable_users);
        let cut = list
            .as_ref()
            .is_some_and(|l| l.total_count > l.nodes.len() as u64);
        let found = list
            .into_iter()
            .flat_map(|l| l.nodes)
            .flatten()
            .find(|u| u.login.eq_ignore_ascii_case(login))
            .map(|u| Named {
                id: u.id,
                name: u.login,
            });
        if found.is_none() && cut {
            ctx.users_cut.push(login.clone());
        }
        ctx.users.push((login.clone(), found));
    }
    if let Some((full_name, number)) = &ask.duplicate_of {
        let (o, n) = owner_name(full_name)?;
        let read = client
            .graphql::<DuplicateData>(
                DUPLICATE,
                serde_json::json!({ "owner": o, "name": n, "number": number }),
            )
            .await
            .map(|a| a.data.repository.and_then(|r| r.issue));
        ctx.duplicate = Some(none_if_missing(read)?.map(|d| DuplicateFacts {
            node_id: d.id,
            full_name: d.repository.name_with_owner,
            number: d.number,
        }));
    }
    if let Some(kind) = &ask.issue_type {
        let answer = client
            .graphql::<TypesData>(TYPES, serde_json::json!({ "owner": owner, "name": name }))
            .await?;
        let found = answer
            .data
            .repository
            .and_then(|r| r.issue_types)
            .into_iter()
            .flat_map(|l| l.nodes)
            .flatten()
            .find(|t| t.is_enabled != Some(false) && t.name.eq_ignore_ascii_case(kind))
            .map(|t| Named {
                id: t.id,
                name: t.name,
            });
        ctx.issue_type = Some(found);
    }
    if let Some(to) = &ask.transfer_to {
        let (o, n) = owner_name(to)?;
        let read = client
            .graphql::<TargetData>(TARGET, serde_json::json!({ "owner": o, "name": n }))
            .await
            .map(|a| a.data.repository);
        ctx.target = Some(match none_if_missing(read)? {
            Some(r) => Some(repo_facts(host, r)?),
            None => None,
        });
    }
    Ok(ctx)
}

/// The mutation for one step, its variables, and the field that must not
/// be `null` in the answer.
pub fn mutation(issue: &str, step: &Step) -> (&'static str, serde_json::Value, &'static str) {
    use serde_json::json;
    let ids = |list: &[Named]| list.iter().map(|n| n.id.clone()).collect::<Vec<_>>();
    match step {
        Step::Comment { body } => (
            "mutation ($id: ID!, $body: String!) {
              addComment(input: {subjectId: $id, body: $body}) { commentEdge { node { id } } }
            }",
            json!({ "id": issue, "body": body }),
            "addComment",
        ),
        Step::AddLabels(l) => (
            "mutation ($id: ID!, $labels: [ID!]!) {
              addLabelsToLabelable(input: {labelableId: $id, labelIds: $labels}) { labelable { __typename } }
            }",
            json!({ "id": issue, "labels": ids(l) }),
            "addLabelsToLabelable",
        ),
        Step::RemoveLabels(l) => (
            "mutation ($id: ID!, $labels: [ID!]!) {
              removeLabelsFromLabelable(input: {labelableId: $id, labelIds: $labels}) { labelable { __typename } }
            }",
            json!({ "id": issue, "labels": ids(l) }),
            "removeLabelsFromLabelable",
        ),
        Step::AddAssignees(l) => (
            "mutation ($id: ID!, $users: [ID!]!) {
              addAssigneesToAssignable(input: {assignableId: $id, assigneeIds: $users}) { assignable { __typename } }
            }",
            json!({ "id": issue, "users": ids(l) }),
            "addAssigneesToAssignable",
        ),
        Step::RemoveAssignees(l) => (
            "mutation ($id: ID!, $users: [ID!]!) {
              removeAssigneesFromAssignable(input: {assignableId: $id, assigneeIds: $users}) { assignable { __typename } }
            }",
            json!({ "id": issue, "users": ids(l) }),
            "removeAssigneesFromAssignable",
        ),
        Step::Close { reason, duplicate } => (
            "mutation ($id: ID!, $reason: IssueClosedStateReason, $duplicate: ID) {
              closeIssue(input: {issueId: $id, stateReason: $reason, duplicateIssueId: $duplicate}) { issue { id } }
            }",
            json!({
                "id": issue,
                "reason": reason.host(),
                "duplicate": duplicate.as_ref().map(|d| d.node_id.clone()),
            }),
            "closeIssue",
        ),
        Step::Reopen => (
            "mutation ($id: ID!) { reopenIssue(input: {issueId: $id}) { issue { id } } }",
            json!({ "id": issue }),
            "reopenIssue",
        ),
        Step::Transfer { to } => (
            "mutation ($id: ID!, $repo: ID!) {
              transferIssue(input: {issueId: $id, repositoryId: $repo}) { issue { id } }
            }",
            json!({ "id": issue, "repo": to.node_id }),
            "transferIssue",
        ),
        Step::SetType(t) => (
            "mutation ($id: ID!, $type: ID) {
              updateIssueIssueType(input: {issueId: $id, issueTypeId: $type}) { issue { id } }
            }",
            json!({ "id": issue, "type": t.id }),
            "updateIssueIssueType",
        ),
        // The subject is the comment, never the issue: GitHub cannot
        // hide an issue's description.
        Step::Minimize {
            comment,
            classifier,
        } => (
            "mutation ($id: ID!, $classifier: ReportedContentClassifiers!) {
              minimizeComment(input: {subjectId: $id, classifier: $classifier}) { minimizedComment { isMinimized } }
            }",
            json!({ "id": comment, "classifier": classifier.host() }),
            "minimizeComment",
        ),
        Step::Lock => (
            "mutation ($id: ID!) {
              lockLockable(input: {lockableId: $id, lockReason: SPAM}) { lockedRecord { locked } }
            }",
            json!({ "id": issue }),
            "lockLockable",
        ),
        Step::Unlock => (
            "mutation ($id: ID!) {
              unlockLockable(input: {lockableId: $id}) { unlockedRecord { locked } }
            }",
            json!({ "id": issue }),
            "unlockLockable",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data<T: serde::de::DeserializeOwned>(fixture: &str) -> T {
        let answer: serde_json::Value = serde_json::from_str(fixture).unwrap();
        serde_json::from_value(answer["data"].clone()).unwrap()
    }

    /// Live on astral-sh/uv#22579 (2026-11-17): the issue, its labels
    /// and assignees with their IDs, and the viewer's permission.
    #[test]
    fn the_context_reads_the_issue_its_labels_and_assignees() {
        let ctx = to_context(
            &Host::github_com(),
            22579,
            data(include_str!(
                "../tests/fixtures/issue_write_context_uv_22579.json"
            )),
        )
        .unwrap();
        assert_eq!(ctx.repo.full_name, "astral-sh/uv");
        assert_eq!(ctx.repo.db_id, 699_532_645);
        assert_eq!(ctx.repo.owner, "astral-sh");
        assert_eq!(ctx.repo.viewer_permission.as_deref(), Some("READ"));
        assert!(!ctx.repo.is_private && ctx.repo.has_issues && !ctx.repo.archived);
        assert_eq!(ctx.issue.number, 22579);
        assert_eq!(ctx.issue.state, IssueState::Closed);
        assert_eq!(ctx.issue.state_reason.as_deref(), Some("COMPLETED"));
        assert_eq!(ctx.issue.updated_at, "2026-10-15T02:06:25Z");
        assert_eq!(
            ctx.issue.labels,
            vec![Named {
                id: "LA_kwDOKbIFZc8AAAABZ7MKrA".into(),
                name: "bug".into()
            }]
        );
        assert_eq!(ctx.issue.assignees.len(), 1);
        assert_eq!(ctx.issue.assignees[0].name, "charliermarsh");
        assert_eq!(ctx.issue.assignees_total, 1);
    }

    /// A pull request's number has no issue: `NotFound`, never an empty
    /// issue.
    #[test]
    fn no_issue_is_not_found() {
        let answer = serde_json::json!({ "viewer": { "login": "mona" }, "repository": {
            "databaseId": 1, "id": "R_1", "nameWithOwner": "o/r", "isPrivate": false,
            "viewerPermission": "WRITE", "hasIssuesEnabled": true, "isArchived": false,
            "owner": { "login": "o" }, "issue": null } });
        let err = to_context(
            &Host::github_com(),
            5,
            serde_json::from_value(answer).unwrap(),
        )
        .unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::NotFound);
    }

    /// The lookups' real shapes (astral-sh/uv, 2026-11-17).
    #[test]
    fn the_lookups_read_real_answers() {
        let label: LabelData = data(include_str!(
            "../tests/fixtures/issue_write_label_uv_bug.json"
        ));
        assert_eq!(label.repository.unwrap().label.unwrap().name, "bug");
        let none: LabelData = data(include_str!(
            "../tests/fixtures/issue_write_label_uv_missing.json"
        ));
        assert!(none.repository.unwrap().label.is_none());
        let users: UsersData = data(include_str!(
            "../tests/fixtures/issue_write_assignable_uv.json"
        ));
        let users = users.repository.unwrap().assignable_users;
        assert_eq!(users.total_count, 1);
        let users = users.nodes;
        assert_eq!(users[0].as_ref().unwrap().login, "charliermarsh");
        let dup: DuplicateData = data(include_str!(
            "../tests/fixtures/issue_write_duplicate_uv_23202.json"
        ));
        let dup = dup.repository.unwrap().issue.unwrap();
        assert_eq!(
            (dup.number, dup.repository.name_with_owner.as_str()),
            (23202, "astral-sh/uv")
        );
        let target: TargetData = data(include_str!(
            "../tests/fixtures/issue_write_target_ruff.json"
        ));
        let facts = repo_facts(&Host::github_com(), target.repository.unwrap()).unwrap();
        assert_eq!(facts.full_name, "astral-sh/ruff");
        assert_eq!(facts.owner, "astral-sh");
    }

    /// Each step sends its own mutation with IDs only; a close names its
    /// reason and the duplicate's node ID.
    #[test]
    fn each_step_is_one_mutation() {
        let (q, v, field) = mutation(
            "I_1",
            &Step::Close {
                reason: ngt_core::issue_writes::CloseReason::Duplicate,
                duplicate: Some(DuplicateFacts {
                    node_id: "I_2".into(),
                    full_name: "o/r".into(),
                    number: 2,
                }),
            },
        );
        assert!(q.contains("closeIssue"));
        assert_eq!(field, "closeIssue");
        assert_eq!(
            v,
            serde_json::json!({ "id": "I_1", "reason": "DUPLICATE", "duplicate": "I_2" })
        );
        let (_, v, _) = mutation(
            "I_1",
            &Step::AddLabels(vec![Named {
                id: "LA_1".into(),
                name: "bug".into(),
            }]),
        );
        assert_eq!(v, serde_json::json!({ "id": "I_1", "labels": ["LA_1"] }));
    }
}
