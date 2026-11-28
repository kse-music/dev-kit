use devkit::database::{ConnectionConfig, RedisConfig, RedisTopology};

pub fn disposable_redis() -> (ConnectionConfig, String) {
    let read = |name: &str| std::env::var(format!("DEVKIT_TEST_REDIS_{name}"));
    let topology = match read("MODE").as_deref().unwrap_or("standalone") {
        "standalone" => RedisTopology::Standalone,
        "cluster" => RedisTopology::Cluster { nodes: Vec::new() },
        "sentinel" => RedisTopology::Sentinel {
            nodes: Vec::new(),
            service: read("SERVICE").expect("missing disposable Sentinel service name"),
            authenticate_sentinel: false,
        },
        _ => panic!("invalid disposable Redis mode"),
    };
    let config = RedisConfig {
        topology,
        host: read("HOST").expect("missing disposable Redis host"),
        port: read("PORT").unwrap().parse().unwrap(),
        database: read("DATABASE").unwrap().parse().unwrap(),
        user: read("USER").unwrap_or_default(),
        tls: read("TLS").unwrap().parse().unwrap(),
    };
    (
        ConnectionConfig::Redis(config),
        read("PASSWORD").unwrap_or_default(),
    )
}
