use super::{BrowseRequest, DriverKind, Node, Object, Section, TableRename, elasticsearch};
use std::collections::BTreeMap;

#[derive(Default)]
pub(in crate::ui::database) struct CatalogState {
    pub(super) expanded: bool,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    pub(super) nodes: Vec<Node>,
    pub(super) selected: Option<Object>,
    pub(super) list_selection: Option<Object>,
    pub(super) rename: Option<TableRename>,
    pub(super) index_panel: Option<elasticsearch::IndexPanel>,
    pub(super) mongo_show_system: bool,
}

impl CatalogState {
    pub(super) fn is_loading(&self) -> bool {
        self.loading || self.nodes.iter().any(Node::loading)
    }

    pub(super) fn find(&self, object: &Object) -> Option<&Node> {
        Node::find(&self.nodes, object)
    }

    pub(super) fn find_mut(&mut self, object: &Object) -> Option<&mut Node> {
        Node::find_mut(&mut self.nodes, object)
    }

    // Return whether selecting this node requires loading its children.
    pub(super) fn select(&mut self, object: &Object, toggle: bool) -> bool {
        self.selected = Some(object.clone());
        self.clear_list_selection();
        let Some(node) = self.find_mut(object) else {
            return false;
        };
        let expandable = object.can_expand_in_tree();
        if expandable && toggle {
            node.expanded = !node.loaded || !node.expanded;
        }
        (!expandable || node.expanded) && !node.loaded && !node.loading
    }

    pub(super) fn begin_load(
        &mut self,
        kind: DriverKind,
        object: Option<&Object>,
    ) -> Option<(BrowseRequest, Option<u64>)> {
        if let Some(object) = object {
            let request = object.request(kind)?;
            let node = self.find_mut(object)?;
            if node.loading || !node.can_open {
                return None;
            }
            node.loading = true;
            node.error = None;
            return Some((request, Some(node.id)));
        }
        if self.loading {
            return None;
        }
        self.loading = true;
        self.error = None;
        let request = match kind {
            DriverKind::Redis => BrowseRequest::RedisDatabases { only: None },
            DriverKind::Mysql
            | DriverKind::Postgres
            | DriverKind::SqlServer
            | DriverKind::Oracle => BrowseRequest::Namespaces { database: None },
            _ => BrowseRequest::Databases,
        };
        Some((request, None))
    }

    pub(super) fn finish_branch(
        &mut self,
        object: &Object,
        result: Result<Vec<Node>, String>,
    ) -> bool {
        let Some(node) = self.find_mut(object) else {
            return false;
        };
        node.loading = false;
        let mut children = match result {
            Ok(children) => children,
            Err(error) => {
                node.error = Some(error);
                return false;
            }
        };
        // This reply does not contain the contents of lazily loaded children.
        for child in children
            .iter_mut()
            .filter(|child| !child.loaded && child.object.is_navigation_item())
        {
            if let Some(previous) = node
                .children
                .iter_mut()
                .find(|old| old.object == child.object)
            {
                previous.system = child.system;
                std::mem::swap(child, previous);
            }
        }
        node.children = children;
        node.loaded = true;
        node.error = None;
        self.retain_catalog_selection();
        true
    }

    pub(super) fn finish_root(
        &mut self,
        kind: DriverKind,
        result: Result<Vec<Node>, String>,
    ) -> bool {
        self.loading = false;
        let mut nodes = match result {
            Ok(nodes) => nodes,
            Err(error) => {
                self.error = Some(error);
                return false;
            }
        };
        if kind != DriverKind::Elasticsearch {
            let mut previous: BTreeMap<_, _> = std::mem::take(&mut self.nodes)
                .into_iter()
                .filter(|node| matches!(node.object, Object::Database(_)))
                .map(|node| (node.object.name().to_owned(), node))
                .collect();
            for node in &mut nodes {
                if let Object::Database(name) = &node.object
                    && let Some(mut old) = previous.remove(name)
                    && node.can_open == old.can_open
                {
                    old.redis_key_count = node.redis_key_count;
                    old.system = node.system;
                    *node = old;
                }
            }
        }
        self.nodes = nodes;
        self.retain_catalog_selection();
        self.error = None;
        true
    }

    pub(super) fn select_list_item(&mut self, object: Object) {
        self.rename = None;
        self.list_selection = Some(object);
    }

    pub(in crate::ui::database) fn clear_selection(&mut self) {
        self.selected = None;
        self.clear_list_selection();
    }

    fn clear_list_selection(&mut self) {
        self.list_selection = None;
        self.index_panel = None;
        self.rename = None;
    }

    pub(super) fn retain_catalog_selection(&mut self) {
        if self
            .selected
            .as_ref()
            .is_some_and(|object| self.find(object).is_none())
        {
            self.clear_selection();
        } else if self.list_selection.as_ref().is_some_and(|object| {
            !self
                .listed_nodes()
                .iter()
                .any(|node| &node.object == object)
        }) {
            self.clear_list_selection();
        }
    }

    pub(in crate::ui::database) fn filter_list_selection(&mut self, query: &str) {
        if self
            .list_selection
            .as_ref()
            .is_some_and(|object| !object.matches_object_search(query))
        {
            self.clear_list_selection();
        }
    }

    pub(super) fn listed_nodes(&self) -> &[Node] {
        let Some(node) = self
            .selected
            .as_ref()
            .and_then(|selected| self.find(selected))
        else {
            return &[];
        };
        match node.children.as_slice() {
            [folder, ..]
                if matches!(node.object, Object::Schema { .. })
                    && matches!(
                        folder.object,
                        Object::PgFolder {
                            section: Section::Tables,
                            ..
                        }
                    ) =>
            {
                &folder.children
            }
            [folder, ..]
                if matches!(node.object, Object::Database(_))
                    && matches!(
                        folder.object,
                        Object::Folder {
                            section: Section::Tables | Section::Collections | Section::Keys,
                            ..
                        }
                    ) =>
            {
                &folder.children
            }
            children => children,
        }
    }
}
