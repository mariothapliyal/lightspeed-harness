//! A revision is one exact state of a part. Its identifier is the hash of its contents.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::Result;
use crate::ids::{Digest, PartId};
use crate::units::LengthUnit;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionContent {
    pub part: PartId,
    /// The revision this one replaces. `None` only for a part's first revision.
    pub parent: Option<Digest>,
    /// Artifacts by role, for example "geometry" or "drawing".
    pub artifacts: BTreeMap<String, Digest>,
    pub material: Option<String>,
    pub quantity: Option<u32>,
    /// The length unit of each artifact role that does not carry its own,
    /// such as an STL mesh. Left out of the hash when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub units: BTreeMap<String, LengthUnit>,
}

impl RevisionContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(material: &str) -> RevisionContent {
        RevisionContent {
            part: PartId::parse("bracket").unwrap(),
            parent: None,
            artifacts: BTreeMap::from([("geometry".to_owned(), Digest::of(b"step"))]),
            material: Some(material.to_owned()),
            quantity: Some(4),
            units: BTreeMap::new(),
        }
    }

    #[test]
    fn same_content_same_id_and_any_change_gives_a_new_id() {
        assert_eq!(content("6061").id().unwrap(), content("6061").id().unwrap());
        assert_ne!(content("6061").id().unwrap(), content("7075").id().unwrap());
    }

    #[test]
    fn revisions_without_units_keep_their_phase_0_identifier() {
        let json = serde_json::to_string(&content("6061")).unwrap();
        assert!(!json.contains("units"));
        let mut with_unit = content("6061");
        with_unit
            .units
            .insert("geometry".to_owned(), LengthUnit::Inch);
        assert_ne!(with_unit.id().unwrap(), content("6061").id().unwrap());
    }
}
