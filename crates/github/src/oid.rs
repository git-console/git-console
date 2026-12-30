//! Object IDs in GitHub's answers. A field with one of these readers
//! takes only an object ID (`gic_proto::is_oid`): another text fails the
//! read, and the stored rows stay (#1027).

use serde::{Deserialize, Deserializer, de::Error as _};

/// An ID GitHub must give.
pub(crate) fn required<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    let text = String::deserialize(from)?;
    if gic_proto::is_oid(&text) {
        Ok(text)
    } else {
        // Never the text: it is the host's.
        Err(D::Error::custom("not an object ID"))
    }
}

/// An ID GitHub can leave out. Use it with `default`.
pub(crate) fn optional<'de, D: Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    match Option::<String>::deserialize(from)? {
        Some(text) if !gic_proto::is_oid(&text) => Err(D::Error::custom("not an object ID")),
        id => Ok(id),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::{from_value, json};

    #[derive(Deserialize)]
    struct Ids {
        #[serde(deserialize_with = "super::required")]
        a: String,
        #[serde(default, deserialize_with = "super::optional")]
        b: Option<String>,
    }

    #[test]
    fn a_field_takes_an_object_id_only() {
        let id = "a".repeat(40);
        let ok = |v| from_value::<Ids>(v).map(|i| (i.a, i.b)).ok();
        assert_eq!(ok(json!({ "a": id })), Some((id.clone(), None)));
        assert_eq!(ok(json!({ "a": id, "b": null })), Some((id.clone(), None)));
        let both = json!({ "a": id, "b": id });
        assert_eq!(ok(both), Some((id.clone(), Some(id.clone()))));
        for bad in ["", "main", "A"] {
            assert_eq!(ok(json!({ "a": bad })), None, "{bad}");
            let e = from_value::<Ids>(json!({ "a": id, "b": bad })).err();
            assert!(!e.expect("refused").to_string().contains("main"));
        }
    }
}
