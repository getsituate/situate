use std::{collections::HashMap, io, mem::size_of};

use super::{HistoryEntry, Value, invalid, stream};

const INDEX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Default)]
struct Counts {
    messages: usize,
    events: usize,
}

#[derive(Default)]
pub(super) struct Graph {
    by_id: HashMap<String, usize>,
    nodes: Vec<Node>,
    root: Option<usize>,
    charged: usize,
}

struct Node {
    parent: Option<usize>,
    child: Option<usize>,
    sibling: Option<usize>,
    counts: Counts,
    fact: Fact,
    proof: Proof,
}

enum Fact {
    None,
    Input {
        id: String,
        kind: String,
        timestamp: u64,
    },
    LegacyInput(String),
    Action(String),
    ToolResult(String),
    Reply,
}

impl Fact {
    fn read(entry: &HistoryEntry) -> io::Result<Self> {
        let data = &entry.data;
        let string = |v: &Value| v.as_str().map(str::to_owned).ok_or_else(invalid);
        Ok(match entry.kind.as_str() {
            "message" if data.get("input").is_some() => Self::Input {
                id: string(&data["input"]["id"])?,
                kind: string(&data["input"]["kind"])?,
                timestamp: data["input"]["timestamp"].as_u64().ok_or_else(invalid)?,
            },
            "message" if data["message"]["role"] == "assistant" => Self::Reply,
            "message" if data["message"]["role"] == "toolResult" => {
                Self::ToolResult(string(&data["message"]["toolCallId"])?)
            }
            "event" if data["type"] == "input_accepted" && data["data"].get("input").is_some() => {
                Self::LegacyInput(string(&data["runId"])?)
            }
            "action" => Self::Action(string(&data["actionId"])?),
            _ => Self::None,
        })
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Input { id, kind, .. } => id.len() + kind.len(),
            Self::LegacyInput(id) | Self::Action(id) | Self::ToolResult(id) => id.len(),
            Self::None | Self::Reply => 0,
        }
    }
}

#[derive(Default)]
pub(super) struct Proof {
    ancestor: Option<usize>,
    input: Option<(String, bool)>,
    unique_action: bool,
}

pub(super) struct Links<'a> {
    graph: &'a Graph,
    proof: Proof,
}

impl Links<'_> {
    pub(super) fn ancestor(&mut self, id: &Value) -> io::Result<()> {
        self.node(id).map(|_| ())
    }

    fn node(&mut self, id: &Value) -> io::Result<&Fact> {
        let index = *self
            .graph
            .by_id
            .get(id.as_str().ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        if self.proof.ancestor.replace(index).is_some() {
            return Err(invalid());
        }
        Ok(&self.graph.nodes[index].fact)
    }

    pub(super) fn original_input(
        &mut self,
        entry: &Value,
        id: &Value,
        kind: Option<&str>,
        timestamp: &Value,
    ) -> io::Result<()> {
        match self.node(entry)? {
            Fact::Input {
                id: original,
                kind: original_kind,
                timestamp: at,
            } if id.as_str() == Some(original)
                && kind.is_none_or(|kind| original_kind == kind)
                && timestamp.as_u64() == Some(*at) =>
            {
                Ok(())
            }
            _ => Err(invalid()),
        }
    }

    pub(super) fn tool_result(&mut self, entry: &Value, call: &Value) -> io::Result<()> {
        match self.node(entry)? {
            Fact::ToolResult(id) if call.as_str() == Some(id) => Ok(()),
            _ => Err(invalid()),
        }
    }

    pub(super) fn require_input(&mut self, id: &Value, accept_legacy: bool) -> io::Result<()> {
        self.proof.input = Some((id.as_str().ok_or_else(invalid)?.to_owned(), accept_legacy));
        Ok(())
    }

    pub(super) fn unique_action(&mut self) {
        self.proof.unique_action = true;
    }

    pub(super) fn finish(self) -> Proof {
        self.proof
    }
}

impl Graph {
    pub(super) fn links(&self) -> Links<'_> {
        Links {
            graph: self,
            proof: Proof::default(),
        }
    }

    pub(super) fn insert(&mut self, entry: HistoryEntry, proof: Proof) -> io::Result<()> {
        let parent = entry
            .parent_id
            .as_ref()
            .map(|id| self.by_id.get(id).copied().ok_or_else(invalid))
            .transpose()?;
        let fact = Fact::read(&entry)?;
        // Include allocation growth for the nodes, ID lookup, and one active-path key per node.
        let index_bytes =
            3 * (size_of::<Node>() + size_of::<(String, usize)>() + size_of::<(&str, usize)>());
        self.charged += index_bytes
            + entry.id.len()
            + fact.bytes()
            + proof.input.as_ref().map_or(0, |(id, _)| id.len());
        if self.charged > INDEX_BYTES {
            return Err(stream::too_large());
        }
        let index = self.nodes.len();
        if self.by_id.insert(entry.id, index).is_some() {
            return Err(invalid());
        }
        let (mut counts, sibling) = match parent {
            Some(parent) => {
                let node = &mut self.nodes[parent];
                (node.counts, node.child.replace(index))
            }
            None => (Counts::default(), self.root.replace(index)),
        };
        counts.messages += usize::from(entry.kind == "message");
        counts.events += usize::from(entry.kind == "event");
        self.nodes.push(Node {
            parent,
            child: None,
            sibling,
            counts,
            fact,
            proof,
        });
        Ok(())
    }

    pub(super) fn verify_reply(&self, tip: Option<&str>, reply: &str) -> io::Result<()> {
        let target = *self.by_id.get(reply).ok_or_else(invalid)?;
        let mut current = tip.and_then(|id| self.by_id.get(id).copied());
        while let Some(index) = current {
            if index == target && matches!(self.nodes[index].fact, Fact::Reply) {
                return Ok(());
            }
            current = self.nodes[index].parent;
        }
        Err(invalid())
    }

    pub(super) fn verify(
        &self,
        tip: Option<&str>,
        messages: usize,
        events: usize,
    ) -> io::Result<()> {
        let counts = match tip {
            Some(id) => self.nodes[*self.by_id.get(id).ok_or_else(invalid)?].counts,
            None => Counts::default(),
        };
        if (counts.messages, counts.events) != (messages, events) {
            return Err(invalid());
        }
        let mut active = vec![false; self.nodes.len()];
        let mut inputs = HashMap::<&str, usize>::new();
        let mut legacy_inputs = HashMap::<&str, usize>::new();
        let mut actions = HashMap::<&str, usize>::new();
        let mut current = self.root;
        let mut entering = true;
        // Each node is entered and exited once. Sibling branches never share path evidence.
        while let Some(index) = current {
            let node = &self.nodes[index];
            if entering {
                if node.proof.ancestor.is_some_and(|id| !active[id])
                    || node.proof.input.as_ref().is_some_and(|(id, legacy)| {
                        !inputs.contains_key(id.as_str())
                            && !(*legacy && legacy_inputs.contains_key(id.as_str()))
                    })
                {
                    return Err(invalid());
                }
                match &node.fact {
                    Fact::Input { id, .. } if inputs.contains_key(id.as_str()) => {
                        return Err(invalid());
                    }
                    Fact::Action(id)
                        if node.proof.unique_action && actions.contains_key(id.as_str()) =>
                    {
                        return Err(invalid());
                    }
                    _ => (),
                }
                active[index] = true;
            } else {
                active[index] = false;
            }
            let item = match &node.fact {
                Fact::Input { id, .. } => Some((&mut inputs, id.as_str())),
                Fact::LegacyInput(id) => Some((&mut legacy_inputs, id.as_str())),
                Fact::Action(id) => Some((&mut actions, id.as_str())),
                _ => None,
            };
            if let Some((map, key)) = item {
                if entering {
                    *map.entry(key).or_default() += 1;
                } else if let std::collections::hash_map::Entry::Occupied(mut count) =
                    map.entry(key)
                {
                    *count.get_mut() -= 1;
                    if *count.get() == 0 {
                        count.remove();
                    }
                }
            }
            if entering {
                if let Some(child) = node.child {
                    current = Some(child);
                } else {
                    entering = false;
                }
            } else if let Some(sibling) = node.sibling {
                current = Some(sibling);
                entering = true;
            } else {
                current = node.parent;
            }
        }
        Ok(())
    }
}
