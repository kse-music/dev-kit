use super::Merge;
use crate::{
    api::{Container, Request, RequestOutput},
    database::{ConnectionGroup, ConnectionProfile, SavedPassword, SqlDraft},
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
                match output {
                    Output::Loaded(Some(value)) => {
                        out.api
                            .request_outputs
                            .insert(r.id.clone(), Arc::clone(value));
                    }
                    Output::Deferred => {
                        out.api.deferred_outputs.insert(r.id.clone());
                    }
                    Output::Loaded(None) => (),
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
    fn new(w: &'a Workspace) -> Self {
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
            let output = if w.api.deferred_outputs.contains(&r.id) {
                Output::Deferred
            } else {
                Output::Loaded(w.api.request_outputs.get(&r.id))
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
            // Queries belong to the driver that defined their database and schema.
            if queries_changed
                && let Node::Connection(current, _) = node
                && let Some(Node::Connection(original, _)) = base.nodes.get(&id)
                && let Some(Node::Connection(remote, _)) = other.nodes.get(&id)
                && remote.config.kind() != original.config.kind()
                && remote.config.kind() != current.config.kind()
            {
                conflicts.insert(id);
            }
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

impl Merge {
    pub(super) fn resources(
        &mut self,
        base: &Workspace,
        local: &Workspace,
        disk: &Workspace,
        out: &mut Workspace,
    ) {
        let [base_tree, local_tree, disk_tree] = [base, local, disk].map(Tree::new);
        let mut conflicts = BTreeSet::new();
        local_tree.find_conflicts(&base_tree, &disk_tree, &mut conflicts);
        disk_tree.find_conflicts(&base_tree, &local_tree, &mut conflicts);
        self.conflicts |= !conflicts.is_empty();

        // A move can put the same request under different deleted parents on each side.
        // Resolve the full path in the chosen tree before merging unrelated nodes.
        let (chosen, other) = if self.keep_local {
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
        out.api.deferred_outputs.clear();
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
                *self.choose(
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
            let mut queries = self.list(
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
            let preferred = chosen.workspace.database.queries.get(&connection.id);
            self.resolve_query_names(&mut queries, preferred.map_or(&[], Vec::as_slice));
            if !queries.is_empty() {
                out.database.queries.insert(connection.id.clone(), queries);
            }
        }
    }

    // Different IDs can acquire the same name on opposite sides. Restoring
    // one name can expose another collision in a chain of renames.
    fn resolve_query_names(&mut self, queries: &mut Vec<SqlDraft>, preferred: &[SqlDraft]) {
        let mut collisions = SqlDraft::name_conflicts(queries);
        if collisions.is_empty() {
            return;
        }
        self.conflicts = true;
        let preferred: BTreeMap<_, _> = preferred.iter().map(|q| (q.id, q)).collect();
        let mut resolved = BTreeSet::new();
        while !collisions.is_empty() {
            queries.retain_mut(|query| {
                if !collisions.contains(&query.id) {
                    return true;
                }
                resolved.insert(query.id);
                let Some(replacement) = preferred.get(&query.id) else {
                    return false;
                };
                query.clone_from(replacement);
                true
            });
            collisions = SqlDraft::name_conflicts(queries);
            collisions.retain(|id| !resolved.contains(id));
        }
    }
}
