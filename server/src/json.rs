//! JSON read member by member: what serde_json's maps would merge in
//! silence. Shared by the bodies of the HTTP API.

use std::collections::BTreeSet;

use serde::Deserialize;

/// A JSON value with every member of its objects, duplicates kept.
pub enum Node {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    Scalar,
}

impl Node {
    /// The JSON Pointer of the first member sent twice in an object, if any.
    pub fn duplicate(&self) -> Option<String> {
        match self {
            Node::Object(members) => {
                let mut seen = BTreeSet::new();
                members.iter().find_map(|(name, node)| {
                    if seen.insert(name) {
                        node.duplicate().map(|dup| pointer(name) + &dup)
                    } else {
                        Some(pointer(name))
                    }
                })
            }
            Node::Array(items) => items
                .iter()
                .enumerate()
                .find_map(|(i, node)| node.duplicate().map(|dup| format!("/{i}{dup}"))),
            Node::Scalar => None,
        }
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Nodes;
        impl<'de> serde::de::Visitor<'de> for Nodes {
            type Value = Node;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Node::Object(members))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Node::Array(items))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_str<E>(self, _: &str) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_unit<E>(self) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
        }
        d.deserialize_any(Nodes)
    }
}

/// The JSON Pointer of a top-level member (RFC 6901: `~` and `/` escaped).
pub fn pointer(name: &str) -> String {
    format!("/{}", name.replace('~', "~0").replace('/', "~1"))
}
