//! Simplified Chinese strings for the Failover screen.

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "Keep this connection alive by moving to a backup node when the current one stops answering.",
        "当当前节点无法连接时自动切换到备用节点，保持连接可用。",
    ),
    (
        "Enable or disable automatic failover for this subscription",
        "开启或关闭此订阅的自动故障转移",
    ),
    ("Auto Failover", "自动故障转移"),
    ("Off", "已关闭"),
    ("No active group", "未启用任何组"),
    ("Needs nodes", "节点不足"),
    ("Monitoring", "监控中"),
    ("Waiting for core", "等待启动"),
    (
        "Select a subscription in Subscribes to configure failover.",
        "请先在订阅页面选择一个订阅以配置故障转移。",
    ),
    (
        "Add at least two nodes to enable automatic failover.",
        "至少添加两个节点才能启用自动故障转移。",
    ),
    ("Running node", "运行节点"),
    ("Failover groups", "故障转移组"),
    ("New group", "新建组"),
    ("Group", "组"),
    ("Group name", "组名称"),
    ("Active group", "当前使用组"),
    ("Activate group", "启用该组"),
    (
        "Enable this group for automatic failover",
        "启用该组用于自动故障转移",
    ),
    ("Delete group", "删除组"),
    (
        "Each group is an ordered chain of a primary node and its backups. Only the active group is used.",
        "每个组都是一条由主节点和备用节点组成的有序链，只有当前使用组会参与故障转移。",
    ),
    (
        "No failover groups yet. Create one to add a primary and backups.",
        "尚未创建故障转移组，请新建一组并添加主节点与备用节点。",
    ),
    (
        "This group is not active. Activate it to use its chain for automatic failover.",
        "该组未启用。启用后才会用于自动故障转移。",
    ),
    (
        "Turn on Auto Failover to use this chain.",
        "开启自动故障转移后此链才会生效。",
    ),
    (
        "The connection moves to the next node after repeated failures.",
        "连续连接失败后会自动切换到链中的下一个节点。",
    ),
    (
        "No failover chain yet. Add the primary node below.",
        "尚未添加节点，请在下方添加主节点。",
    ),
    ("Primary", "主节点"),
    ("Backup", "备用"),
    (
        "Node is not available for the selected core",
        "该节点在所选内核中不可用",
    ),
    ("Move up", "上移"),
    ("Move down", "下移"),
    ("Remove from chain", "从链中移除"),
    (
        "No other nodes are available in this subscription.",
        "此订阅中没有其他可用节点。",
    ),
    ("Node to add to the failover chain", "要添加到故障转移链的节点"),
    ("Add to chain", "添加到链"),
];
