//! Simplified Chinese strings for the Xray settings panel (General, Routing,
//! DNS, TUN and Advanced sections).

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    // Section headings
    ("Xray-core · General", "Xray-core · 通用"),
    ("Xray-core · Routing", "Xray-core · 路由"),
    ("Xray-core · DNS", "Xray-core · DNS"),
    ("Xray-core · TUN", "Xray-core · TUN"),
    ("Xray-core · Advanced", "Xray-core · 高级"),
    // Panel header and save status
    (
        "Changes apply immediately and restart the running core.",
        "更改会立即生效，并重启正在运行的核心。",
    ),
    (
        "Changes are saved now and apply the next time a core starts.",
        "更改会立即保存，并在下次启动核心时生效。",
    ),
    (
        "Applying changes to the running core...",
        "正在将更改应用到运行中的核心...",
    ),
    ("Saving...", "正在保存..."),
    // General · Logging
    ("Logging", "日志"),
    ("Log level", "日志级别"),
    (
        "Verbosity written to the core log",
        "写入核心日志的详细程度",
    ),
    // General · Multiplexing
    ("Multiplexing", "多路复用"),
    (
        "Multiplex connections on the proxy outbound",
        "在代理出栈上多路复用连接",
    ),
    ("Mux concurrency", "Mux 并发数"),
    (
        "Maximum simultaneous multiplexed streams",
        "同时多路复用的最大流数量",
    ),
    ("XUDP concurrency", "XUDP 并发数"),
    (
        "UDP sessions multiplexed over one connection. 0 disables XUDP.",
        "通过单个连接多路复用的 UDP 会话数。0 表示禁用 XUDP。",
    ),
    ("QUIC (UDP 443) via mux", "通过 Mux 的 QUIC（UDP 443）"),
    (
        "Reject asks apps to fall back to TCP, allow tunnels QUIC, skip bypasses mux for it",
        "拒绝会让应用回退到 TCP，允许会通过代理转发 QUIC，跳过则对该流量不使用 Mux",
    ),
    ("Reject", "拒绝"),
    ("Allow", "允许"),
    ("Skip mux", "跳过 Mux"),
    // General · Local Ports
    ("Local Ports", "本地端口"),
    ("Dynamic local ports", "动态本地端口"),
    (
        "Choose a new random free SOCKS/HTTP port on every core start. The system proxy and tests use the actual ports.",
        "每次启动核心时随机选择新的空闲 SOCKS/HTTP 端口。系统代理和测试会使用实际端口。",
    ),
    ("SOCKS port", "SOCKS 端口"),
    (
        "Loopback port used by apps and the system proxy",
        "应用和系统代理使用的回环端口",
    ),
    ("HTTP port", "HTTP 端口"),
    ("Must differ from the SOCKS port", "必须与 SOCKS 端口不同"),
    ("Session", "会话"),
    ("Restart Xray after screen unlock", "锁屏解锁后重启 Xray"),
    (
        "Restart the running Xray core when the desktop session is unlocked. Enable this if the connection stops working after the Debian/GNOME screen locks.",
        "桌面会话解锁后自动重启正在运行的 Xray 核心。若 Debian/GNOME 锁屏后连接失效，可开启此项。",
    ),
    (
        "Enter a valid port between 1 and 65535.",
        "请输入 1 到 65535 之间的有效端口。",
    ),
    // General · Local Network Access
    ("Local Network Access", "局域网访问"),
    ("Allow LAN connections", "允许局域网连接"),
    (
        "Let other devices on this network use this machine as a proxy",
        "允许本网络中的其他设备将此机器用作代理",
    ),
    ("Username", "用户名"),
    (
        "Leave both this and the password empty to accept connections without authentication",
        "用户名和密码均留空时，将接受无需认证的连接",
    ),
    ("Password", "密码"),
    (
        "Must be set together with the username",
        "必须与用户名同时设置",
    ),
    ("No password", "无密码"),
    (
        "Only one of the two fields is filled in, so authentication stays off. Set both a username and a password to require them.",
        "两个字段中只有一个已填写，因此认证仍处于关闭状态。同时设置用户名和密码后才会要求认证。",
    ),
    (
        "LAN clients must send this username and password (SOCKS5 user/pass or HTTP basic auth).",
        "局域网客户端必须发送此用户名和密码（SOCKS5 用户名/密码或 HTTP 基本认证）。",
    ),
    (
        "Without a username and password, anyone who can reach this machine on the network can use the proxy. Only enable this on a trusted network.",
        "未设置用户名和密码时，网络中的任何人都能访问此机器并使用代理。请仅在可信网络上启用。",
    ),
    ("LAN proxy ports", "局域网代理端口"),
    (
        "Point other devices at this machine's LAN address with these ports",
        "让其他设备使用这些端口连接此机器的局域网地址",
    ),
    (
        "The next core start prefers these ports, and picks a free one if they are busy",
        "下次启动核心时会优先使用这些端口；若端口被占用，则自动选择空闲端口",
    ),
    ("LAN IP", "局域网 IP"),
    (
        "Could not detect this machine's LAN address. Use its network IP with the ports above.",
        "无法检测到此机器的局域网地址。请使用其网络 IP 和上述端口。",
    ),
    (
        "Local applications keep using the loopback ports without a password, so the system proxy and built-in tests are unaffected.",
        "本地应用仍会使用回环端口且无需密码，因此系统代理和内置测试不受影响。",
    ),
    // Routing · Bypass
    ("Bypass", "绕过"),
    ("Bypass mainland China", "绕过中国大陆"),
    (
        "Send Chinese domains and IPs direct",
        "中国大陆的域名和 IP 直连",
    ),
    (
        "Bypass LAN and private networks",
        "绕过局域网和私有网络",
    ),
    ("Keep local addresses off the proxy", "本地地址不经过代理"),
    ("Block ads", "屏蔽广告"),
    (
        "Reject geosite:category-ads-all",
        "拒绝 geosite:category-ads-all",
    ),
    ("Block QUIC (UDP 443)", "屏蔽 QUIC (UDP 443)"),
    (
        "Make QUIC-capable apps fall back to TCP so the routing rules see their traffic",
        "让支持 QUIC 的应用回退到 TCP，以便路由规则能够识别其流量",
    ),
    // Routing · Custom bypass
    ("Custom bypass", "自定义绕过"),
    ("Bypass list", "绕过列表"),
    ("Examples", "示例"),
    ("Add rule", "添加规则"),
    ("Rules", "规则"),
    (
        "One rule per line. A domain, IP, CIDR, or Xray prefix such as domain:, geosite:, or geoip:. Lines starting with # are ignored.",
        "每行一条规则。支持域名、IP、CIDR 或 Xray 前缀，例如 domain:、geosite: 或 geoip:。以 # 开头的行会被忽略。",
    ),
    ("Line", "第"),
    ("not a valid rule.", "行不是有效的规则。"),
    ("already in the bypass list.", "行已在绕过列表中。"),
    (
        "One rule per line: <matcher> <direct|proxy|block>. Lines starting with # are ignored.",
        "每行一条规则：<匹配项> <direct|proxy|block>。以 # 开头的行会被忽略。",
    ),
    ("not a valid outbound rule.", "行不是有效的出栈规则。"),
    (
        "already in the outbound rules.",
        "行已在出栈规则中。",
    ),
    (
        "Domains and IPs that connect directly, one entry per line",
        "直连的域名和 IP，每行一条",
    ),
    (
        "Accepts domains (example.com, *.example.com), IPs and CIDRs (10.0.0.0/8, 2001:db8::/32), and Xray prefixes such as domain:, full:, keyword:, regexp:, geosite: and geoip:. Lines starting with # are ignored.",
        "支持域名（example.com、*.example.com）、IP 和 CIDR（10.0.0.0/8、2001:db8::/32），以及 Xray 前缀，例如 domain:、full:、keyword:、regexp:、geosite: 和 geoip:。以 # 开头的行会被忽略。",
    ),
    // Routing · Outbound rules
    ("Outbound rules", "出栈规则"),
    (
        "Send a domain or IP to the proxy, direct, or the blackhole",
        "将域名或 IP 发送到代理、直连或黑洞",
    ),
    (
        "One rule per line: <domain-or-ip> <direct|proxy|block>. Rules run before the bypass rules above, so they can override them. Domain and IP syntax matches the bypass list.",
        "每行一条规则：<domain-or-ip> <direct|proxy|block>。这些规则会在上述绕过规则之前执行，因此可以覆盖它们。域名和 IP 语法与绕过列表相同。",
    ),
    // Routing · Resolution
    ("Resolution", "解析"),
    ("Domain strategy", "域名策略"),
    (
        "When Xray resolves a destination while routing",
        "Xray 在路由时解析目标地址的时机",
    ),
    (
        "Geo rules use the geodata downloaded in Core Management. Download Xray geodata there before enabling them.",
        "地理规则使用在核心管理中下载的地理数据。启用这些规则前，请先在核心管理中下载 Xray 地理数据。",
    ),
    // DNS · Resolvers
    ("Resolvers", "解析器"),
    ("Local DNS server", "本地 DNS 服务器"),
    (
        "Resolves bypassed domains (China, private and the custom bypass list); empty uses the system resolver",
        "解析被绕过的域名（中国大陆、私有网络及自定义绕过列表）；留空则使用系统解析器",
    ),
    ("Remote DNS server", "远程 DNS 服务器"),
    (
        "Resolves proxied domains; the query is routed through the proxy, so it answers from the exit's region",
        "解析走代理的域名；查询会经代理转发，因此由出口所在地区返回结果",
    ),
    (
        "1.1.1.1 or https://1.1.1.1/dns-query",
        "1.1.1.1 或 https://1.1.1.1/dns-query",
    ),
    (
        "Both resolvers can be enabled together: the local server answers bypassed domains and the remote server answers everything else. With only one set, it answers every query. While Fake DNS is on, proxied domains are answered by Fake DNS, so the remote server is not used.",
        "两个解析器可以同时启用：本地服务器解析被绕过的域名，远程服务器解析其余所有域名。若只设置一个，则由它响应所有查询。开启 FakeDNS 后，走代理的域名由 FakeDNS 应答，因此不会使用远程服务器。",
    ),
    // DNS · Fake DNS
    ("Fake DNS", "FakeDNS"),
    ("Enable Fake DNS", "启用 FakeDNS"),
    (
        "Answer with synthetic IPs and recover the domain through sniffing",
        "使用合成 IP 应答，并通过嗅探还原域名",
    ),
    (
        "Fake DNS is only used while TUN mode is enabled in the TUN tab.",
        "仅在 TUN 标签页启用 TUN 模式时才会使用 FakeDNS。",
    ),
    ("Fake IP pool", "Fake IP 池"),
    (
        "IPv4 CIDR used for synthetic answers",
        "用于合成应答的 IPv4 CIDR",
    ),
    ("Pool size", "池大小"),
    (
        "Maximum number of cached fake mappings",
        "缓存假映射的最大数量",
    ),
    (
        "When IPv6 is enabled a 2001:2::/48 pool is added automatically.",
        "启用 IPv6 时会自动添加 2001:2::/48 地址池。",
    ),
    (
        "On Arch Linux, authorize the system DNS takeover once in Settings → General. Until then FakeDNS cannot capture system DNS; core starts never ask for a password.",
        "在 Arch Linux 上，请先在“设置 → 通用”中授权一次系统 DNS 接管。未授权前 FakeDNS 无法接管系统 DNS；启动核心不会弹出密码框。",
    ),
    ("Authorize System DNS Takeover", "授权接管系统 DNS"),
    (
        "Authorized. FakeDNS can point systemd-resolved at the TUN without asking for a password.",
        "已授权。FakeDNS 可以直接让 systemd-resolved 指向 TUN，不再询问密码。",
    ),
    (
        "Not authorized. FakeDNS cannot capture system DNS until you authorize it here.",
        "未授权。在你于此处授权之前，FakeDNS 无法接管系统 DNS。",
    ),
    ("Authorize FakeDNS", "授权 FakeDNS"),
    ("Remove authorization", "移除授权"),
    (
        "FakeDNS authorization removed. Restart the core to restore the normal DNS.",
        "已移除 FakeDNS 授权。重启核心后恢复系统默认 DNS。",
    ),
    (
        "FakeDNS authorization installed. Restart the core to apply it.",
        "FakeDNS 授权已安装。重启核心后生效。",
    ),
    (
        "One-time administrator prompt. It installs a scoped polkit rule for systemd-resolved; later core starts do not ask again.",
        "仅需一次管理员授权。它会为 systemd-resolved 安装一条限定范围的 polkit 规则；之后启动核心不再询问。",
    ),
    // TUN · TUN Interface
    ("TUN Interface", "TUN 接口"),
    ("Enable TUN mode", "启用 TUN 模式"),
    (
        "Route all system traffic through Xray without app-level proxy settings",
        "无需应用级代理设置，将所有系统流量路由到 Xray",
    ),
    (
        "TUN needs network administrator privileges (CAP_NET_ADMIN, CAP_NET_RAW). Cloak DX asks for them automatically when the core starts with TUN enabled; you can also grant them now.",
        "TUN 需要网络管理员权限（CAP_NET_ADMIN、CAP_NET_RAW）。启用 TUN 启动核心时 Cloak DX 会自动请求权限，也可以现在手动授予。",
    ),
    (
        "Waiting for administrator authorization...",
        "正在等待管理员授权...",
    ),
    (
        "TUN permissions granted. Enable TUN mode if needed, then start the core.",
        "已授予 TUN 权限。如需使用请启用 TUN 模式，然后启动核心。",
    ),
    ("Grant TUN permission", "授予 TUN 权限"),
    (
        "The permission is stored on the selected Xray binary; grant it again after the core is updated.",
        "该权限存储在所选 Xray 二进制文件上；更新核心后需要重新授予。",
    ),
    // TUN · IPv6
    ("Enable IPv6", "启用 IPv6"),
    (
        "Allow AAAA lookups and add IPv6 TUN addresses and routes",
        "允许 AAAA 查询，并添加 IPv6 TUN 地址和路由",
    ),
    // TUN · Interface
    ("Interface", "接口"),
    ("Interface name", "接口名称"),
    ("Empty lets Xray pick an available name", "留空则由 Xray 自动选择可用名称"),
    (
        "Maximum packet size on the interface",
        "接口上的最大数据包大小",
    ),
    ("Stack", "网络栈"),
    ("Network stack implementation", "网络栈实现"),
    (
        "Xray's TUN always uses its built-in stack; this preference applies to cores that support choosing one.",
        "Xray 的 TUN 始终使用其内置网络栈；此偏好仅适用于支持选择网络栈的核心。",
    ),
    ("IPv4 gateway", "IPv4 网关"),
    (
        "Address prefix assigned to the TUN interface",
        "分配给 TUN 接口的地址前缀",
    ),
    ("Auto route", "自动路由"),
    (
        "Add default routes and bind Xray outbounds to the physical interface",
        "添加默认路由，并将 Xray 出栈绑定到物理接口",
    ),
    ("Strict route", "严格路由"),
    (
        "Use split default routes so existing routes cannot bypass the TUN",
        "使用拆分默认路由，避免现有路由绕过 TUN",
    ),
    (
        "Strict route only takes effect while Auto route is enabled.",
        "仅在启用自动路由时，严格路由才会生效。",
    ),
    (
        "IPv6 gateway fc00::1/64 and its routes are added automatically while IPv6 is enabled above.",
        "在上方启用 IPv6 时，会自动添加 IPv6 网关 fc00::1/64 及其路由。",
    ),
    // Advanced · Sniffing
    ("Sniffing", "嗅探"),
    ("Enable sniffing", "启用嗅探"),
    (
        "Recover the hostname from HTTP, TLS and QUIC handshakes so domain rules also match apps that connect by IP",
        "从 HTTP、TLS 和 QUIC 握手中还原主机名，使域名规则也能匹配通过 IP 连接的应用",
    ),
    ("Detect plain HTTP requests", "检测明文 HTTP 请求"),
    (
        "Read the server name from the TLS handshake",
        "从 TLS 握手读取服务器名称",
    ),
    (
        "Read the server name from QUIC Initial packets",
        "从 QUIC Initial 数据包读取服务器名称",
    ),
    ("Route only", "仅用于路由"),
    (
        "Use the sniffed hostname for routing only, keeping the original address for the connection",
        "嗅探到的主机名仅用于路由，连接仍使用原始地址",
    ),
    (
        "TUN keeps sniffing on while FakeDNS is enabled, otherwise the fake addresses cannot be mapped back to their domains.",
        "启用 FakeDNS 时，TUN 会保持嗅探开启，否则无法将假地址映射回对应域名。",
    ),
    // Advanced · Fragment
    ("Fragment", "分片"),
    ("Enable fragment", "启用分片"),
    (
        "Split the TLS ClientHello sent to the node into small pieces to evade DPI",
        "将发送到节点的 TLS ClientHello 拆分为小片段，以规避 DPI",
    ),
    ("Packets", "数据包"),
    (
        "Which packets to split: tlshello or a packet range such as 1-3",
        "要拆分的数据包：tlshello 或类似 1-3 的数据包范围",
    ),
    ("Length", "长度"),
    (
        "Bytes per fragment, as a count or a range such as 100-200",
        "每个分片的字节数，可为单个数值或类似 100-200 的范围",
    ),
    ("Interval", "间隔"),
    (
        "Milliseconds between fragments, as a count or a range such as 10-20",
        "分片之间的毫秒间隔，可为单个数值或类似 10-20 的范围",
    ),
    (
        "Some networks or nodes reject fragmented handshakes; turn fragment off if a node stops connecting. Fragment applies to node links; full Xray JSON subscriptions keep their own transport settings.",
        "某些网络或节点会拒绝分片握手；如果某个节点无法连接，请关闭分片。分片仅适用于节点链接；完整的 Xray JSON 订阅会保留其自身的传输设置。",
    ),
    // General · Logging (new)
    ("DNS query log", "DNS 查询日志"),
    (
        "Include DNS queries in the core log",
        "在核心日志中包含 DNS 查询",
    ),
    ("Mask addresses in logs", "日志中的地址脱敏"),
    (
        "Hide full IPv4/IPv6 addresses written by Xray",
        "隐藏 Xray 写入的完整 IPv4/IPv6 地址",
    ),
    ("Off", "关闭"),
    ("Quarter", "四分之一"),
    ("Half", "一半"),
    ("Full", "完全"),
    // Routing · Expanded matchers
    (
        "One rule per line: <matcher> <direct|proxy|block>. Matchers include domains/IPs, process:<name|path>, port:, sourcePort:, localPort:, network:, sourceIP:, localIP:, inboundTag:, protocol:, user: and vlessRoute:. Rules run before the bypass rules above, so they can override them.",
        "每行一条规则：<matcher> <direct|proxy|block>。匹配项包括域名/IP、process:<名称|路径>、port:、sourcePort:、localPort:、network:、sourceIP:、localIP:、inboundTag:、protocol:、user: 和 vlessRoute:。这些规则会在上述绕过规则之前执行，因此可以覆盖它们。",
    ),
    // DNS · New behavior
    ("DNS behavior", "DNS 行为"),
    ("Query strategy", "查询策略"),
    ("Which address families Xray asks for", "Xray 请求的地址族"),
    ("Automatic", "自动"),
    ("Use IP (both families)", "使用 IP（双栈）"),
    ("Use IPv4", "使用 IPv4"),
    ("Use IPv6", "使用 IPv6"),
    ("Follow system", "跟随系统"),
    ("DNS hosts", "DNS Hosts"),
    (
        "Static answers, one domain=address per line. A line may map to several comma-separated addresses.",
        "静态解析结果，每行一个 domain=address。一行可以映射到多个以逗号分隔的地址。",
    ),
    ("EDNS client IP", "EDNS 客户端 IP"),
    (
        "Optional IPv4/IPv6 address sent as EDNS Client Subnet. Empty disables it.",
        "可选的 IPv4/IPv6 地址，作为 EDNS Client Subnet 发送。留空则禁用。",
    ),
    ("Disable DNS cache", "禁用 DNS 缓存"),
    (
        "Always ask the upstream resolver instead of reusing cached answers",
        "始终询问上游解析器，不复用缓存结果",
    ),
    ("Serve stale answers", "提供过期缓存"),
    (
        "Return an expired cached answer while a refresh is in flight",
        "在刷新进行时返回已过期的缓存结果",
    ),
    ("Stale answer lifetime", "过期缓存有效期"),
    (
        "Seconds a stale answer stays valid. 0 means no expiry.",
        "过期缓存保持有效的秒数。0 表示永不过期。",
    ),
    ("Enable parallel query", "启用并行查询"),
    (
        "Race grouped upstream resolvers instead of querying them one by one",
        "对分组的上游解析器并发查询，而不是逐个查询",
    ),
    ("Use system hosts", "使用系统 Hosts"),
    (
        "Append the operating system hosts file to the static answers",
        "将操作系统 hosts 文件追加到静态解析结果",
    ),
    ("Disable DNS fallback", "禁用 DNS 回退"),
    (
        "Do not ask the remaining servers when a matched server returns no usable answer",
        "匹配的服务器没有可用结果时，不再询问其余服务器",
    ),
    ("Disable fallback on match", "匹配时禁用回退"),
    (
        "Skip fallback servers when the server's domain list matched",
        "当服务器的域名列表匹配时跳过回退服务器",
    ),
    ("Remote DNS options", "远程 DNS 选项"),
    ("Domains for the remote server", "远程服务器域名"),
    (
        "Domains that should prefer this server. Comma or newline separated.",
        "应优先使用此服务器的域名。使用逗号或换行分隔。",
    ),
    ("Expected IPs", "预期 IP"),
    (
        "Only accept these IP ranges from the remote server. Empty accepts all.",
        "仅接受来自远程服务器的这些 IP 范围。留空则接受全部。",
    ),
    ("Remote DNS timeout", "远程 DNS 超时"),
    (
        "Milliseconds before the query moves on to the next server",
        "查询转到下一个服务器前的毫秒数",
    ),
    ("Skip fallback for the remote server", "远程服务器跳过回退"),
    (
        "Exclude the remote server from the fallback list",
        "将远程服务器从回退列表中排除",
    ),
    ("Remote server is final", "远程服务器为最终服务器"),
    (
        "Stop after this server instead of trying later servers",
        "在此服务器之后停止，不再尝试后续服务器",
    ),
    // TUN · new DNS takeover
    ("Let Xray take over system DNS", "让 Xray 接管系统 DNS"),
    (
        "Fallback for non-Arch systems: point systemd-resolved at the TUN gateway. Requires systemd-resolved 240+.",
        "非 Arch 系统的后备方案：将 systemd-resolved 指向 TUN 网关。需要 systemd-resolved 240+。",
    ),
    (
        "On Arch, the app's own resolvectl takeover is used instead. Leave this off unless the app reports that system DNS cannot be captured.",
        "在 Arch 上会改用应用自身的 resolvectl 接管。除非应用提示无法捕获系统 DNS，否则请保持关闭。",
    ),
    // Advanced · Sniffing (new)
    ("Metadata only", "仅元数据"),
    (
        "Use connection metadata instead of waiting for client data. Disabled automatically while FakeDNS is active.",
        "使用连接元数据，而不等待客户端数据。FakeDNS 启用时会自动禁用。",
    ),
    ("Excluded domains", "排除域名"),
    (
        "Matching sniffed domains keep their original destination. Comma or newline separated.",
        "匹配的嗅探域名保持原始目标。使用逗号或换行分隔。",
    ),
    ("Excluded IPs", "排除 IP"),
    (
        "Matching destination IPs keep their original destination. Comma or newline separated.",
        "匹配的目标 IP 保持原始目标。使用逗号或换行分隔。",
    ),
    // Advanced · Dialer
    ("Dialer", "拨号器"),
    ("TCP Fast Open", "TCP Fast Open"),
    (
        "Reduce connection setup latency where the kernel and server support it",
        "在内核和服务器支持时降低连接建立延迟",
    ),
    ("Happy Eyeballs", "Happy Eyeballs"),
    (
        "Race IPv4 and IPv6 connection attempts. Not used together with fragment's dialer proxy.",
        "并行尝试 IPv4 和 IPv6 连接。不会与分片的 dialer proxy 同时使用。",
    ),
    ("Happy Eyeballs delay", "Happy Eyeballs 延迟"),
    ("Milliseconds between connection attempts (1-5000)", "连接尝试之间的毫秒数（1-5000）"),
    ("TCP congestion control", "TCP 拥塞控制"),
    (
        "Linux only. BBR is usually the best choice on modern kernels.",
        "仅限 Linux。在现代内核上 BBR 通常是最佳选择。",
    ),
    ("System default", "系统默认"),
    ("BBR", "BBR"),
    ("CUBIC", "CUBIC"),
    ("Reno", "Reno"),
    // Advanced · Connection policy
    ("Connection policy", "连接策略"),
    ("Handshake timeout", "握手超时"),
    (
        "Seconds allowed for an inbound handshake (default 60)",
        "入站握手允许的秒数（默认 60）",
    ),
    ("Idle timeout", "空闲超时"),
    (
        "Seconds before an idle connection is closed (default 300)",
        "空闲连接关闭前的秒数（默认 300）",
    ),
    ("Policy buffer size", "策略缓冲区大小"),
    (
        "Per-request buffer in KB. 0 keeps Xray's default.",
        "每个请求的缓冲区大小（KB）。0 表示使用 Xray 默认值。",
    ),
];
