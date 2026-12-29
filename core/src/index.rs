//! The drive tree, built by folding channel messages in id order.
//! Held in memory only, so names of encrypted drives never touch the disk.
use crate::Result;
use crate::crypto::MasterKey;
use crate::format::{FileMeta, Op, PartMeta, Record};
use crate::names;
use crate::remote::Msg;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Version {
    pub blob: String,
    pub size: u64,
    pub modified: i64,
    pub parts: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Node {
    pub id: String,
    pub parent: String,
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub modified: i64,
    pub added: i64,
    pub blob: String,
    pub parts: u32,
    pub versions: Vec<Version>,
    pub trashed: bool,
    pub favorite: bool,
    pub hidden: bool,
    pub archived: bool,
    pub tags: Vec<String>,
    pub icon: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PartLoc {
    pub msg: i32,
    pub date: i64,
    pub meta: PartMeta,
    /// Forwarded from elsewhere: stored unencrypted and without a hash.
    pub raw: bool,
}

#[derive(Default)]
pub struct State {
    pub nodes: HashMap<String, Node>,
    pub blobs: HashMap<String, BTreeMap<u32, PartLoc>>,
    pub activity: Vec<(i64, String)>,
    pub last_msg: i32,
    pub revision: u64,
    /// (parent, lower-case name) of every node that is not itself trashed.
    taken: HashMap<(String, String), String>,
    search: Option<(u64, rusqlite::Connection)>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Compact, versioned snapshot of folded drive state for fast reloads.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexSnapshot {
    pub version: u32,
    pub last_msg: i32,
    pub nodes: Vec<Node>,
    pub blobs: HashMap<String, BTreeMap<u32, PartLoc>>,
}

impl State {
    pub fn to_snapshot(&self) -> IndexSnapshot {
        IndexSnapshot {
            version: 1,
            last_msg: self.last_msg,
            nodes: self.nodes.values().cloned().collect(),
            blobs: self.blobs.clone(),
        }
    }

    pub fn from_snapshot(snap: IndexSnapshot) -> Result<Self> {
        if snap.version != 1 {
            return Err(crate::Error::Invalid(format!(
                "unsupported snapshot version {}",
                snap.version
            )));
        }
        let mut nodes = HashMap::with_capacity(snap.nodes.len());
        let mut taken = HashMap::new();
        for node in snap.nodes {
            if !node.trashed {
                taken.insert(
                    (node.parent.clone(), node.name.to_lowercase()),
                    node.id.clone(),
                );
            }
            nodes.insert(node.id.clone(), node);
        }
        Ok(Self {
            nodes,
            blobs: snap.blobs,
            activity: Vec::new(),
            last_msg: snap.last_msg,
            revision: 1,
            taken,
            search: None,
        })
    }

    pub fn apply(&mut self, msg: &Msg, key: Option<&MasterKey>) {
        self.last_msg = self.last_msg.max(msg.id);
        self.revision += 1;
        // A record that fails to parse or authenticate is treated as foreign.
        let record = Record::decode(&msg.text, key).unwrap_or(None);
        match record {
            Some(Record::Part(part)) if msg.doc.is_some() => self.add_part(msg, part, false),
            Some(Record::File { file, part }) if msg.doc.is_some() => {
                self.add_part(msg, part, false);
                self.commit(file, msg.date);
            }
            Some(Record::Ops { at, ops }) => {
                for op in ops {
                    self.op(op, at);
                }
            }
            _ => self.import(msg),
        }
    }

    fn import(&mut self, msg: &Msg) {
        let Some((size, name)) = &msg.doc else { return };
        let id = format!("x{}", msg.id);
        let meta = PartMeta {
            blob: id.clone(),
            i: 0,
            sz: *size,
            ..Default::default()
        };
        self.add_part(msg, meta, true);
        let file = FileMeta {
            id: id.clone(),
            n: name.clone(),
            sz: *size,
            mt: msg.date,
            blob: id,
            parts: 1,
            ..Default::default()
        };
        self.commit(file, msg.date);
    }

    fn add_part(&mut self, msg: &Msg, meta: PartMeta, raw: bool) {
        if valid_id(&meta.blob) {
            let loc = PartLoc {
                msg: msg.id,
                date: msg.date,
                meta,
                raw,
            };
            self.blobs
                .entry(loc.meta.blob.clone())
                .or_default()
                .insert(loc.meta.i, loc);
        }
    }

    fn log(&mut self, at: i64, text: String) {
        self.activity.push((at, text));
        if self.activity.len() > 500 {
            self.activity.drain(..100);
        }
    }

    fn is_dir(&self, id: &str) -> bool {
        id.is_empty() || self.nodes.get(id).is_some_and(|n| n.dir)
    }

    /// True when `id` is `ancestor` or lies below it.
    pub fn within(&self, id: &str, ancestor: &str) -> bool {
        let mut cur = id;
        for _ in 0..=self.nodes.len() {
            if cur == ancestor {
                return true;
            }
            match self.nodes.get(cur) {
                Some(n) => cur = &n.parent,
                None => return false,
            }
        }
        false
    }

    /// The visible node with this name directly inside `parent`.
    pub fn child(&self, parent: &str, name: &str) -> Option<&Node> {
        let id = self.taken.get(&(parent.to_string(), name.to_lowercase()))?;
        self.nodes.get(id)
    }

    pub fn free_name(&self, parent: &str, name: &str, except: &str) -> String {
        names::unique(&names::sanitize(name), |c| {
            self.child(parent, c).is_some_and(|n| n.id != except)
        })
    }

    /// Insert or replace a node, keeping the name index in step.
    fn put(&mut self, node: Node) {
        self.remove(&node.id.clone());
        if !node.trashed {
            self.taken.insert(
                (node.parent.clone(), node.name.to_lowercase()),
                node.id.clone(),
            );
        }
        self.nodes.insert(node.id.clone(), node);
    }

    fn remove(&mut self, id: &str) -> Option<Node> {
        let node = self.nodes.remove(id)?;
        let key = (node.parent.clone(), node.name.to_lowercase());
        if self.taken.get(&key).is_some_and(|owner| owner == id) {
            self.taken.remove(&key);
        }
        Some(node)
    }

    fn commit(&mut self, f: FileMeta, at: i64) {
        if !valid_id(&f.id) || !valid_id(&f.blob) || f.parts > 100_000 {
            return;
        }
        if let Some(node) = self.nodes.get_mut(&f.id) {
            // Without `rep` this is a duplicate of an earlier message: ignore.
            if f.rep && !node.dir && node.blob != f.blob {
                let old = Version {
                    blob: std::mem::replace(&mut node.blob, f.blob),
                    size: node.size,
                    modified: node.modified,
                    parts: node.parts,
                };
                node.versions.retain(|v| v.blob != node.blob);
                node.versions.push(old);
                node.size = f.sz;
                node.parts = f.parts;
                node.modified = f.mt;
                let name = node.name.clone();
                self.log(at, format!("Updated {name}"));
            }
            return;
        }
        let parent = if self.is_dir(&f.par) {
            f.par
        } else {
            String::new()
        };
        let name = self.free_name(&parent, &f.n, &f.id);
        self.log(at, format!("Added {name}"));
        let node = Node {
            id: f.id.clone(),
            parent,
            name,
            size: f.sz,
            modified: f.mt,
            added: at,
            blob: f.blob,
            parts: f.parts,
            ..Default::default()
        };
        self.put(node);
    }

    fn op(&mut self, op: Op, at: i64) {
        match op {
            Op::Commit(f) => self.commit(f, at),
            Op::Mkdir { id, par, n } => {
                if !valid_id(&id) || self.nodes.contains_key(&id) {
                    return;
                }
                let parent = if self.is_dir(&par) {
                    par
                } else {
                    String::new()
                };
                let name = self.free_name(&parent, &n, &id);
                self.log(at, format!("Created folder {name}"));
                let node = Node {
                    id: id.clone(),
                    parent,
                    name,
                    dir: true,
                    added: at,
                    modified: at,
                    ..Default::default()
                };
                self.put(node);
            }
            Op::Rename { id, n } => {
                let Some(node) = self.nodes.get(&id) else {
                    return;
                };
                let (parent, old) = (node.parent.clone(), node.name.clone());
                let name = self.free_name(&parent, &n, &id);
                self.log(at, format!("Renamed {old} to {name}"));
                if let Some(mut node) = self.remove(&id) {
                    node.name = name;
                    self.put(node);
                }
            }
            Op::Move { id, par } => {
                // Refuse moves that would create a cycle.
                if !self.is_dir(&par) || self.within(&par, &id) {
                    return;
                }
                let Some(node) = self.nodes.get(&id) else {
                    return;
                };
                let name = self.free_name(&par, &node.name, &id);
                self.log(at, format!("Moved {name}"));
                if let Some(mut node) = self.remove(&id) {
                    node.parent = par;
                    node.name = name;
                    self.put(node);
                }
            }
            Op::Trash { ids, on } => {
                for id in ids {
                    let Some(node) = self.nodes.get(&id) else {
                        continue;
                    };
                    let name = if on {
                        node.name.clone()
                    } else {
                        self.free_name(&node.parent, &node.name, &id)
                    };
                    self.log(
                        at,
                        format!("{} {name}", if on { "Trashed" } else { "Restored" }),
                    );
                    if let Some(mut node) = self.remove(&id) {
                        node.trashed = on;
                        node.name = name;
                        self.put(node);
                    }
                }
            }
            Op::Delete { ids } => {
                let doomed: Vec<String> = self
                    .nodes
                    .keys()
                    .filter(|n| ids.iter().any(|id| self.within(n, id)))
                    .cloned()
                    .collect();
                for id in doomed {
                    if let Some(n) = self.remove(&id) {
                        self.log(at, format!("Deleted {}", n.name));
                    }
                }
            }
            Op::Flags {
                ids,
                fav,
                hidden,
                archived,
            } => {
                for id in ids {
                    if let Some(n) = self.nodes.get_mut(&id) {
                        n.favorite = fav.unwrap_or(n.favorite);
                        n.hidden = hidden.unwrap_or(n.hidden);
                        n.archived = archived.unwrap_or(n.archived);
                    }
                }
            }
            Op::Tags { id, tags } => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.tags = tags
                        .iter()
                        .take(20)
                        .map(|t| t.chars().take(32).collect())
                        .collect();
                }
            }
            Op::Icon { id, icon } => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.icon = icon.chars().take(16).collect();
                }
            }
        }
    }

    /// A node is in the trash if it or any ancestor is.
    pub fn in_trash(&self, id: &str) -> bool {
        let mut cur = id;
        for _ in 0..=self.nodes.len() {
            match self.nodes.get(cur) {
                Some(n) if n.trashed => return true,
                Some(n) => cur = &n.parent,
                None => return false,
            }
        }
        false
    }

    /// All parts of a blob, or `None` if any is missing.
    pub fn parts(&self, blob: &str, count: u32) -> Option<Vec<PartLoc>> {
        if count == 0 {
            return Some(Vec::new());
        }
        let map = self.blobs.get(blob)?;
        (0..count).map(|i| map.get(&i).cloned()).collect()
    }

    /// Find an existing non-trashed single-part file with the exact same size
    /// and SHA-256 plaintext hash so uploads can reuse its blob without re-sending.
    pub fn find_duplicate_blob(&self, size: u64, sha256_hex: &str) -> Option<String> {
        if sha256_hex.is_empty() {
            return None;
        }
        self.nodes
            .values()
            .filter(|n| !n.dir && !n.trashed && n.size == size && n.parts == 1)
            .find(|n| {
                self.blobs
                    .get(&n.blob)
                    .and_then(|parts| parts.get(&0))
                    .is_some_and(|p| !p.raw && p.meta.h == sha256_hex)
            })
            .map(|n| n.blob.clone())
    }

    /// Every blob that some file or version still needs.
    pub fn referenced(&self) -> HashSet<String> {
        self.nodes
            .values()
            .flat_map(|n| {
                n.versions
                    .iter()
                    .map(|v| v.blob.clone())
                    .chain([n.blob.clone()])
            })
            .collect()
    }

    /// Prefix search over names and tags using FTS5.
    pub fn search(&mut self, query: &str) -> Result<Vec<String>> {
        if self
            .search
            .as_ref()
            .is_none_or(|(rev, _)| *rev != self.revision)
        {
            let db = rusqlite::Connection::open_in_memory()?;
            db.execute_batch(
                "CREATE VIRTUAL TABLE f USING fts5(id UNINDEXED, name, tags, tokenize='unicode61 remove_diacritics 2');
                 BEGIN;",
            )?;
            {
                let mut insert = db.prepare("INSERT INTO f VALUES (?1, ?2, ?3)")?;
                for n in self.nodes.values() {
                    insert.execute([&n.id, &n.name, &n.tags.join(" ")])?;
                }
            }
            db.execute_batch("COMMIT;")?;
            self.search = Some((self.revision, db));
        }
        let terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(|t| format!("\"{t}\"*"))
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let (_, db) = self.search.as_ref().expect("built above");
        let mut stmt = db.prepare("SELECT id FROM f WHERE f MATCH ?1 ORDER BY rank LIMIT 500")?;
        let ids = stmt
            .query_map([terms.join(" ")], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: i32, text: String, doc: Option<(u64, String)>) -> Msg {
        Msg {
            id,
            date: 1000 + id as i64,
            text,
            doc,
        }
    }

    #[test]
    fn finds_duplicate_blob_only_for_matching_active_single_part_file() {
        let mut s = State::default();
        let file = FileMeta {
            id: "f1".into(),
            par: String::new(),
            n: "report.pdf".into(),
            sz: 123,
            mt: 100,
            blob: "blob1".into(),
            parts: 1,
            rep: false,
        };
        let part = PartMeta {
            blob: "blob1".into(),
            i: 0,
            sz: 123,
            h: "abc123".into(),
            salt: String::new(),
        };
        let rec = Record::File { file, part }.encode(None).unwrap();
        s.apply(&msg(1, rec, Some((123, "report.pdf".into()))), None);

        assert_eq!(
            s.find_duplicate_blob(123, "abc123").as_deref(),
            Some("blob1")
        );
        assert_eq!(s.find_duplicate_blob(124, "abc123"), None);
        assert_eq!(s.find_duplicate_blob(123, "other"), None);
        assert_eq!(s.find_duplicate_blob(123, ""), None);

        let trash = Record::Ops {
            at: 200,
            ops: vec![Op::Trash {
                ids: vec!["f1".into()],
                on: true,
            }],
        }
        .encode(None)
        .unwrap();
        s.apply(&msg(2, trash, None), None);
        assert_eq!(s.find_duplicate_blob(123, "abc123"), None);
    }

    #[test]
    fn index_snapshot_round_trips_state_and_rejects_unknown_version() {
        let mut s = State::default();
        let file = FileMeta {
            id: "f1".into(),
            par: String::new(),
            n: "notes.md".into(),
            sz: 42,
            mt: 500,
            blob: "b1".into(),
            parts: 1,
            rep: false,
        };
        let part = PartMeta {
            blob: "b1".into(),
            i: 0,
            sz: 42,
            h: "deadbeef".into(),
            salt: String::new(),
        };
        let rec = Record::File { file, part }.encode(None).unwrap();
        s.apply(&msg(7, rec, Some((42, "notes.md".into()))), None);

        let snap = s.to_snapshot();
        let json = serde_json::to_vec(&snap).unwrap();
        let decoded: IndexSnapshot = serde_json::from_slice(&json).unwrap();
        let restored = State::from_snapshot(decoded).unwrap();
        assert_eq!(restored.last_msg, 7);
        assert_eq!(restored.nodes.len(), 1);
        assert_eq!(restored.nodes["f1"].name, "notes.md");
        assert_eq!(
            restored.find_duplicate_blob(42, "deadbeef").as_deref(),
            Some("b1")
        );

        let mut bad = snap;
        bad.version = 99;
        assert!(State::from_snapshot(bad).is_err());
    }
}
