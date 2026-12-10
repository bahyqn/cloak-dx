//! Simplified Chinese strings for this area of the interface.

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    ("Proxy Nodes", "代理节点"),
    (
        "Sort by latency, download speed, or address & Google exit",
        "按延迟、下载速度或地址与 Google 出口排序",
    ),
    ("Sort nodes", "节点排序"),
    ("Locate selected node", "定位到当前节点"),
    ("Switch proxy core", "切换代理内核"),
    ("Latency", "延迟"),
    ("Download speed", "下载速度"),
    ("Address & exit", "地址与出口"),
    ("Test Latency", "测试延迟"),
    (
        "Testing latency and Google exit for all nodes...",
        "正在测试所有节点的延迟与 Google 出口...",
    ),
    ("Speed Test All", "全部测速"),
    (
        "Running a speed test for all nodes...",
        "正在为所有节点执行速度测试...",
    ),
    ("Hide Timeout", "隐藏超时"),
    ("Hide without exit", "隐藏无出口"),
    (
        "All nodes are without exit data. Turn off Hide without exit to show them.",
        "所有节点都没有出口数据。关闭“隐藏无出口”即可显示。",
    ),
    (
        "Waiting for Google exit results...",
        "正在等待 Google 出口结果...",
    ),
    (
        "No subscription selected. Select one in Subscribes.",
        "未选择订阅。请在“订阅”中选择一个。",
    ),
    (
        "The selected subscription has no parsed nodes. Refresh it from Subscribes first.",
        "所选订阅没有已解析的节点。请先在“订阅”中刷新。",
    ),
    (
        "All nodes failed their last test. Turn off Hide Timeout to show them.",
        "所有节点在上次测试中均失败。关闭“隐藏超时”即可显示。",
    ),
    ("Google exit", "Google 出口"),
    ("Google exit IP", "Google 出口 IP"),
    ("Test Google exit", "测试 Google 出口"),
    ("Test Google exit for", "测试 Google 出口："),
    ("Test latency & Google exit", "测试延迟与 Google 出口"),
    (
        "Test latency and Google exit for",
        "测试延迟与 Google 出口：",
    ),
    ("Exit region", "出口区域"),
    ("Speed Test", "速度测试"),
    ("Speed test for", "速度测试："),
    ("IPPure human share of the exit", "IPPure 真人流量占比"),
    ("IPPure bot share of the exit", "IPPure 机器人流量占比"),
    ("Failed", "失败"),
    ("Latency test failed", "延迟测试失败"),
    ("Speed test failed", "速度测试失败"),
    ("Google exit test failed", "Google 出口测试失败"),
    (
        "Latency and Google exit tests finished.",
        "延迟与 Google 出口测试已完成。",
    ),
    ("Speed test finished.", "速度测试已完成。"),
    ("Google exit tests finished.", "Google 出口测试已完成。"),
    (
        "Node switched. This subscription format restarts the core.",
        "已切换节点。此订阅格式会重启核心。",
    ),
    ("Node switched.", "已切换节点。"),
    (
        "The node does not answer. Choose another node.",
        "该节点无响应，请选择其他节点。",
    ),
    ("Could not switch node", "无法切换节点"),
];
