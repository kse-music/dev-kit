use super::{ContainerKind, SavedApi};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub(super) struct TreeEntry {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) kind: Option<ContainerKind>,
    pub(super) method: Option<String>,
    search: Option<[String; 2]>,
}

pub(super) struct TreeRow {
    pub(super) entry: Rc<TreeEntry>,
    pub(super) depth: usize,
    pub(super) collapsed: bool,
}

struct VisibleRows {
    query: String,
    collapsed: Vec<String>,
    rows: Rc<[TreeRow]>,
}

#[derive(Default)]
pub(super) struct RequestTree {
    roots: Vec<Rc<TreeEntry>>,
    children: HashMap<String, Vec<Rc<TreeEntry>>>,
    visible: Option<VisibleRows>,
}

impl RequestTree {
    pub(super) fn new(saved: &SavedApi) -> Self {
        let mut tree = Self::default();
        for container in &saved.containers {
            tree.siblings(container.parent.as_deref())
                .push(Rc::new(TreeEntry {
                    id: container.id.clone(),
                    name: container.name.clone(),
                    kind: Some(container.kind),
                    method: None,
                    search: None,
                }));
        }
        for request in &saved.requests {
            tree.siblings(request.parent.as_deref())
                .push(Rc::new(TreeEntry {
                    id: request.id.clone(),
                    name: request.name.clone(),
                    kind: None,
                    method: Some(request.method.clone()),
                    search: Some([request.name.to_lowercase(), request.url.to_lowercase()]),
                }));
        }
        for siblings in std::iter::once(&mut tree.roots).chain(tree.children.values_mut()) {
            siblings.sort_by(|a, b| {
                b.kind
                    .is_some()
                    .cmp(&a.kind.is_some())
                    .then(a.name.cmp(&b.name))
            });
        }
        tree
    }

    fn siblings(&mut self, parent: Option<&str>) -> &mut Vec<Rc<TreeEntry>> {
        match parent {
            Some(parent) => self.children.entry(parent.to_owned()).or_default(),
            None => &mut self.roots,
        }
    }

    pub(super) fn rows(&mut self, query: &str, collapsed: &[String]) -> Rc<[TreeRow]> {
        if let Some(visible) = &self.visible
            && visible.query == query
            && visible.collapsed == collapsed
        {
            return visible.rows.clone();
        }

        let folded = collapsed.iter().map(String::as_str).collect();
        let mut rows = Vec::new();
        self.append_rows(&self.roots, 0, query, &folded, &mut rows);
        let rows: Rc<[TreeRow]> = rows.into();
        self.visible = Some(VisibleRows {
            query: query.to_owned(),
            collapsed: collapsed.to_vec(),
            rows: rows.clone(),
        });
        rows
    }

    fn append_rows(
        &self,
        siblings: &[Rc<TreeEntry>],
        depth: usize,
        query: &str,
        folded: &HashSet<&str>,
        rows: &mut Vec<TreeRow>,
    ) {
        for entry in siblings {
            if !query.is_empty()
                && entry
                    .search
                    .as_ref()
                    .is_some_and(|terms| !terms.iter().any(|term| term.contains(query)))
            {
                continue;
            }
            let collapsed = entry.kind.is_some() && folded.contains(entry.id.as_str());
            rows.push(TreeRow {
                entry: entry.clone(),
                depth,
                collapsed,
            });
            if entry.kind.is_some()
                && !collapsed
                && depth < self.children.len()
                && let Some(children) = self.children.get(&entry.id)
            {
                self.append_rows(children, depth + 1, query, folded, rows);
            }
        }
    }
}
