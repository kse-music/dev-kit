use super::connection::RedisConnection;
use crate::database::RedisNode;
use anyhow::Result;
use redis::{
    FromRedisValue,
    cluster_routing::{MultipleNodeRoutingInfo, RoutingInfo, SingleNodeRoutingInfo},
};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

const CACHE_BYTES: usize = 16 * 1024 * 1024;
const CACHE_AGE: Duration = Duration::from_secs(60);

type ScanBatch = (u64, Vec<Vec<u8>>);

struct NodeScan {
    route: Option<RoutingInfo>,
    cursor: u64,
    pending: std::vec::IntoIter<Vec<u8>>,
}

impl NodeScan {
    fn new(route: Option<RoutingInfo>, (cursor, keys): ScanBatch) -> Self {
        Self {
            route,
            cursor,
            pending: keys.into_iter(),
        }
    }
}

pub(super) struct KeyScan {
    pattern: String,
    kind: Option<String>,
    started: Instant,
    nodes: Option<VecDeque<NodeScan>>,
    keys: Vec<Arc<[u8]>>,
    seen: HashSet<Arc<[u8]>>,
    bytes: usize,
}

impl KeyScan {
    pub(super) fn new(pattern: &str, kind: Option<&str>) -> Self {
        Self {
            pattern: pattern.to_owned(),
            kind: kind.map(str::to_owned),
            started: Instant::now(),
            nodes: None,
            keys: Vec::new(),
            seen: HashSet::new(),
            bytes: 0,
        }
    }

    pub(super) fn matches(&self, pattern: &str, kind: Option<&str>) -> bool {
        self.pattern == pattern
            && self.kind.as_deref() == kind
            && self.started.elapsed() < CACHE_AGE
    }

    pub(super) fn cacheable(&self) -> bool {
        self.bytes <= CACHE_BYTES
    }

    pub(super) async fn keys(
        &mut self,
        connection: &mut RedisConnection,
        offset: usize,
        end: usize,
    ) -> Result<Vec<Arc<[u8]>>> {
        let command = |cursor| {
            let mut command = redis::cmd("SCAN");
            command.arg(cursor).arg("COUNT").arg(100);
            if !self.pattern.is_empty() {
                command.arg("MATCH").arg(&self.pattern);
            }
            if let Some(kind) = &self.kind {
                command.arg("TYPE").arg(kind);
            }
            command
        };

        if self.nodes.is_none() {
            // Redis cursors belong to the node that issued them.
            let nodes = match connection {
                RedisConnection::Direct(conn) => {
                    VecDeque::from([NodeScan::new(None, command(0).query_async(conn).await?)])
                }
                RedisConnection::Cluster(conn) => {
                    let response = conn
                        .route_command(
                            command(0),
                            RoutingInfo::MultiNode((MultipleNodeRoutingInfo::AllMasters, None)),
                        )
                        .await?;
                    BTreeMap::<String, ScanBatch>::from_redis_value(response)?
                        .into_iter()
                        .map(|(address, batch)| {
                            let RedisNode { host, port } = address.parse()?;
                            let route = RoutingInfo::SingleNode(SingleNodeRoutingInfo::ByAddress {
                                host,
                                port,
                            });
                            Ok(NodeScan::new(Some(route), batch))
                        })
                        .collect::<Result<_>>()?
                }
            };
            self.nodes = Some(nodes);
        }
        let nodes = self.nodes.as_mut().unwrap();
        while self.keys.len() < end {
            let Some(node) = nodes.front_mut() else { break };
            if let Some(key) = node.pending.next() {
                if !self.seen.contains(key.as_slice()) {
                    // The ordered list and duplicate check share the same bytes.
                    self.bytes = self.bytes.saturating_add(64 + key.len());
                    let key: Arc<[u8]> = key.into();
                    self.seen.insert(key.clone());
                    self.keys.push(key);
                }
            } else if node.cursor == 0 {
                nodes.pop_front();
            } else {
                let scan = command(node.cursor);
                let (cursor, keys): ScanBatch = match (&mut *connection, &node.route) {
                    (RedisConnection::Cluster(conn), Some(route)) => {
                        ScanBatch::from_redis_value(conn.route_command(scan, route.clone()).await?)?
                    }
                    _ => connection.query(&scan).await?,
                };
                node.cursor = cursor;
                node.pending = keys.into_iter();
            }
        }
        Ok(self
            .keys
            .get(offset..end.min(self.keys.len()))
            .unwrap_or_default()
            .to_vec())
    }
}
