use super::{Merge, Recovery};
use crate::{
    api::{Container, Request, RequestOutput},
    database::{ConnectionGroup, ConnectionProfile, SavedPassword},
    workspace::Workspace,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ResourceId<'a> {
    Api(&'a str),
    Group(&'a str),
    Connection(&'a str),
}

#[derive(PartialEq)]
enum Output<'a> {
    Deferred,
    Loaded(Option<&'a Arc<RequestOutput>>),
}

#[derive(PartialEq)]
enum Node<'a> {
    Container(&'a Container),
    Request(&'a Request, Output<'a>),
    Group(&'a ConnectionGroup),
    Connection(&'a ConnectionProfile, Option<&'a SavedPassword>),
}

impl<'a> Node<'a> {
    fn parent(&self) -> Option<ResourceId<'a>> {
        match self {
            Self::Container(c) => c.parent.as_deref().map(ResourceId::Api),
            Self::Request(r, _) => r.parent.as_deref().map(ResourceId::Api),
            Self::Group(_) => None,
            Self::Connection(c, _) => c.group.as_deref().map(ResourceId::Group),
        }
    }

    fn append(&self, out: &mut Workspace) {
        match self {
            Self::Container(c) => out.api.containers.push((*c).clone()),
            Self::Request(r, output) => {
                out.api.requests.push((*r).clone());
                if let Output::Loaded(Some(value)) = output {
                    out.api
                        .request_outputs
                        .insert(r.id.clone(), Arc::clone(value));
                }
            }
            Self::Group(g) => out.database.groups.push((*g).clone()),
            Self::Connection(c, password) => {
                out.database.connections.push((*c).clone());
                if let Some(value) = password {
                    out.database
                        .passwords
                        .insert(c.id.clone(), (*value).clone());
                }
            }
        }
    }
}

struct Tree<'a> {
    order: Vec<ResourceId<'a>>,
    nodes: BTreeMap<ResourceId<'a>, Node<'a>>,
    workspace: &'a Workspace,
}

impl<'a> Tree<'a> {
    fn new(w: &'a Workspace, base: &'a Workspace, local: &Workspace, disk: &'a Workspace) -> Self {
        let mut nodes = BTreeMap::new();
        let mut order = Vec::new();
        let mut add = |id, node| {
            order.push(id);
            nodes.insert(id, node);
        };
        for c in &w.api.containers {
            add(ResourceId::Api(&c.id), Node::Container(c));
        }
        for r in &w.api.requests {
            // Unopened outputs follow disk. An explicitly replaced output is a local edit.
            let output = if !w.api.deferred_outputs.contains(&r.id) {
                Output::Loaded(w.api.request_outputs.get(&r.id))
            } else if local.api.deferred_outputs.contains(&r.id) {
                Output::Loaded(
                    base.api
                        .request_outputs
                        .get(&r.id)
                        .or_else(|| disk.api.request_outputs.get(&r.id)),
                )
            } else {
                Output::Deferred
            };
            add(ResourceId::Api(&r.id), Node::Request(r, output));
        }
        for g in &w.database.groups {
            add(ResourceId::Group(&g.id), Node::Group(g));
        }
        for c in &w.database.connections {
            add(
                ResourceId::Connection(&c.id),
                Node::Connection(c, w.database.passwords.get(&c.id)),
            );
        }
        Self {
            order,
            nodes,
            workspace: w,
        }
    }

    fn ancestors(&self, id: ResourceId<'a>) -> impl Iterator<Item = ResourceId<'a>> + '_ {
        std::iter::successors(Some(id), |id| self.nodes.get(id)?.parent()).take(self.nodes.len())
    }

    // A deleted parent and edits below it must be resolved as one choice, including
    // unchanged siblings. Independent edits under surviving parents still merge by ID.
    fn find_conflicts(&self, base: &Self, other: &Self, conflicts: &mut BTreeSet<ResourceId<'a>>) {
        let mut roots = BTreeSet::new();
        for (&id, node) in &self.nodes {
            let queries_changed = match id {
                ResourceId::Connection(key) => {
                    self.workspace.database.queries.get(key)
                        != base.workspace.database.queries.get(key)
                }
                _ => false,
            };
            if !queries_changed && base.nodes.get(&id) == Some(node) {
                continue;
            }
            roots.extend(
                self.ancestors(id)
                    .filter(|key| base.nodes.contains_key(key) && !other.nodes.contains_key(key)),
            );
        }
        self.include_subtrees(&roots, conflicts);
    }

    fn include_subtrees(
        &self,
        roots: &BTreeSet<ResourceId<'a>>,
        conflicts: &mut BTreeSet<ResourceId<'a>>,
    ) {
        if !roots.is_empty() {
            conflicts.extend(
                self.nodes
                    .keys()
                    .copied()
                    .filter(|&id| self.ancestors(id).any(|key| roots.contains(&key))),
            );
        }
    }
}

impl Recovery {
    pub(super) fn merge_resources(&self, out: &mut Workspace, merge: &mut Merge) {
        let (base, local, disk) = (&self.base, &self.local, &self.disk);
        let [base_tree, local_tree, disk_tree] =
            [base, local, disk].map(|w| Tree::new(w, base, local, disk));
        let mut conflicts = BTreeSet::new();
        local_tree.find_conflicts(&base_tree, &disk_tree, &mut conflicts);
        disk_tree.find_conflicts(&base_tree, &local_tree, &mut conflicts);
        merge.conflicts |= !conflicts.is_empty();

        // A move can put the same request under different deleted parents on each side.
        // Resolve the full path in the chosen tree before merging unrelated nodes.
        let (chosen, other) = if merge.keep_local {
            (&local_tree, &disk_tree)
        } else {
            (&disk_tree, &local_tree)
        };
        let required = conflicts
            .iter()
            .flat_map(|&id| chosen.ancestors(id))
            .filter(|id| !other.nodes.contains_key(id))
            .collect();
        chosen.include_subtrees(&required, &mut conflicts);

        out.api.containers.clear();
        out.api.requests.clear();
        out.api.request_outputs.clear();
        out.database.groups.clear();
        out.database.connections.clear();
        out.database.passwords.clear();
        out.database.queries.clear();
        let mut seen = BTreeSet::new();
        for id in disk_tree.order.iter().chain(&local_tree.order) {
            if !seen.insert(*id) {
                continue;
            }
            let node = if conflicts.contains(id) {
                chosen.nodes.get(id)
            } else {
                *merge.choose(
                    &base_tree.nodes.get(id),
                    &local_tree.nodes.get(id),
                    &disk_tree.nodes.get(id),
                )
            };
            if let Some(node) = node {
                node.append(out);
            }
        }
        for connection in &out.database.connections {
            if conflicts.contains(&ResourceId::Connection(&connection.id)) {
                if let Some(queries) = chosen.workspace.database.queries.get(&connection.id) {
                    out.database
                        .queries
                        .insert(connection.id.clone(), queries.clone());
                }
                continue;
            }
            let queries = merge.list(
                base.database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                local
                    .database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                disk.database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                |query| query.id,
            );
            if !queries.is_empty() {
                out.database.queries.insert(connection.id.clone(), queries);
            }
        }
    }
}
