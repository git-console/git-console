# Correlation links, "what broke main" and reverts

Date: 2026-09-26. Evidence: **H** primary docs, source or a live API call;
**M** reputable secondary; **L** vendor claim. For NEX-51, NEX-68, NEX-69.

## 1. The changes between the last green and the first red run

- **LUCI Milo (Chromium) "blamelist":** the commits from the closest
  ancestor with a finished build of the same builder (not cancelled, not
  an infra failure) to the failing build. A commit with no build of its
  own joins the next build's list. Newest first. **H**
- **Chromium, GitLab, TeamCity:** flaky means "failed, then passed on a
  retry of the same code". GitLab's "broken master" is a failure that a
  retry does not fix. **H**
- **Jenkins "culprits", TeamCity "responsible":** they name people.
  GitLab: "the intent of a revert is never to place blame"; Chromium
  renamed "sheriff" to "gardener". **H**
- Only bisection services and merge queues (LUCI Bisection, Trunk,
  Graphite, Aviator) prove one culprit, by running the build again.
  Everything else shows a range. **H/L**
- **GitHub Actions:** a workflow skipped by a path filter creates no run.
  A commit without a run is not green. **H**
- **CircleCI, Buildkite:** no range view. A CircleCI forum request asks
  for one. **M**

## 2. Merged PR to merge commit, CI on main and release

- **GitHub:** a merged PR says "merged commit 450bb68 into trunk". A PR
  has no "released in" field; only a commit page lists the tags that hold
  it. **H**
- **GitLab MR:** "Changes merged into {branch} with {sha}", then the
  pipeline of the target branch after the merge, then "Deployed to". **H**
- **Gerrit** "Included In", **Sentry** "Released in / next release",
  **Jira** Released, Unreleased and `unknown`: all keep "not released yet"
  apart from "unknown". **H**

## 3. Drill-down in terminal tools

- **k9s:** Enter pushes a new view; `esc` goes back. **H**
- **tig, gitui, gh-dash:** Enter (or a preview) opens a split that
  follows the cursor. **H**
- **lazygit, gh-dash:** `o` opens the item in the browser. lazygit: `G`
  opens the PR, `y` copies. **H**

## 4. Reverts

- **git:** subject `Revert "<subject>"`, body `This reverts commit <sha>.`;
  a revert of a revert is `Reapply "<subject>"`. **H**
- **GitHub's Revert button:** a new PR on branch `revert-<n>-<branch>`,
  title `Revert "<title>"`, body `Reverts owner/repo#<n>`. In a repo with
  merge commits, the merge commit has no "This reverts commit" line
  (cli/cli #14203, live API). GitHub stores no link; the old PR only gets
  a "mentioned" event. **H**
- **GitLab** parses the same text; only **Gerrit** stores `revert_of`. **H**

## Implications

- The PR view of a merged PR: where it landed, as GitHub words it, then
  the CI on that commit and the first release, each with its own
  "unknown".
- Enter on a landed commit pushes its PR view (k9s); `esc` goes back.
- "What broke main" (NEX-68): the range from the last finished,
  not-cancelled run of the same workflow; commits without a run join the
  range. Say "range" and "first failure"; never "culprit" or a person.
  A failure that passed on a retry of the same commit is its own state.
- Reverts (NEX-69): parse both forms: `This reverts commit <40-hex>` in a
  commit message, and `Reverts owner/repo#<n>` in a PR body. The text is
  untrusted.

## Sources

pkg.go.dev/go.chromium.org/luci/milo/api/service/v1;
chromium.googlesource.com/chromium/src/+/refs/tags/76.0.3809.108/docs/sheriff.md;
github.com/luci/luci-go/tree/main/bisection/proto/v1;
javadoc.jenkins.io/hudson/model/AbstractBuild.html;
jetbrains.com/help/teamcity/investigating-and-muting-build-failures.html;
buildkite.com/docs/pipelines/configure/notify;
docs.github.com (workflow syntax, commits, reverting a pull request);
gitlab.com/gitlab-com/content-sites/handbook (engineering workflow);
discuss.circleci.com/t/find-first-pipeline-where-job-started-failing/44435;
docs.gitlab.com/user/project/merge_requests/widgets;
gerrit-review.googlesource.com/Documentation/rest-api-changes.html;
docs.sentry.io; support.atlassian.com (manage versions);
github.com/derailed/k9s; github.com/jesseduffield/lazygit;
github.com/gitui-org/gitui; github.com/dlvhdr/gh-dash; github.com/jonas/tig;
github.com/git/git (sequencer.c); github.com/cli/cli/pull/14202 and 14203.
