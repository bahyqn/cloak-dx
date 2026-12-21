//! Simplified Chinese strings for the mihomo settings panel.
//!
//! Kept separate from the sing-box and Xray catalogs so each engine's
//! translations can grow with its own options without touching another
//! engine.

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    // Panel headings and hints
    ("mihomo · General", "mihomo · 通用"),
    ("mihomo · Routing", "mihomo · 路由"),
    ("mihomo · DNS", "mihomo · DNS"),
    ("mihomo · TUN", "mihomo · TUN"),
    ("mihomo · Advanced", "mihomo · 高级"),
    (
        "These options are saved immediately and take effect the next time mihomo starts.",
        "这些选项会立即保存，并在下次启动 mihomo 时生效。",
    ),
    (
        "Saved. mihomo will use these settings when it starts.",
        "已保存。mihomo 启动后将使用这些设置。",
    ),
    // TUN
    (
        "Route all system traffic through mihomo without app-level proxy settings",
        "无需应用级代理设置即可让所有系统流量经过 mihomo",
    ),
    (
        "TUN needs administrator capabilities on the mihomo binary (CAP_NET_ADMIN, CAP_NET_RAW). Cloak DX asks for them automatically when mihomo starts with TUN enabled; you can also grant them now.",
        "TUN 需要 mihomo 二进制具备管理员能力（CAP_NET_ADMIN、CAP_NET_RAW）。启用 TUN 启动 mihomo 时 Cloak DX 会自动请求权限，也可以现在手动授予。",
    ),
    (
        "The permission is stored on the selected mihomo binary; grant it again after the core is updated.",
        "权限存储在选中的 mihomo 二进制上；核心更新后需要重新授予。",
    ),
    ("Name of the TUN device created by mihomo", "mihomo 创建的 TUN 设备名称"),
    ("Auto detect interface", "自动检测网卡"),
    (
        "Bind outbound traffic to the interface that holds the default route",
        "将出站流量绑定到默认路由所在的网卡",
    ),
    // Advanced
    ("State", "状态"),
    ("Remember selected node", "记住所选节点"),
    (
        "Restore the last selected node after a restart",
        "重启后恢复上次选择的节点",
    ),
];
