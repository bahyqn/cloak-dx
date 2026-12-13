# Cloak DX 代码审计与修复记录

> 审计日期：2026-12-13
> 基线：`main`（审计前 clippy 无警告、291 个单元测试通过；修复后 299 项通过）
> 目标平台：Debian 13（主），同时保留并验证 Arch Linux 专用分支，未删除任何 Arch 处理。

状态说明：

- **已修复**：本次已修改代码并有测试/编译验证。
- **保留**：已确认存在，但出于兼容性或风险考虑本次不修改，已记录原因。

---

## 0. 本次需求实现

### 0.1 Network 页 IPPure 改为下拉选择（为后续检测站点预留）

- **已修复**：Network 页的 IPPure 卡片标题改为 `IP Check`，卡片头部新增检测站点下拉框；当前只有 `IPPure` 一个选项，后续在 `IpCheckProvider::ALL` 中追加即可自动出现在下拉框中。
- 选择结果持久化到 `app_settings.ip_check_provider`，重启后保持。
- `network_test.rs` 新增 `IpCheckProvider`（`ALL` / `value` / `from_value` / `label`）和统一入口 `test_ip_check(socks_port, provider)`；新增站点只需实现一个返回 `IppureResult` 的探测函数并在 match 中分派。
- Network 页、Dashboard 的 Test All、Failover 的 group test 都改为使用当前选中的检测站点。
- 风险等级、IP 类型、原生/广播标签原本硬编码中文在服务层，已改为英文 i18n key，由 UI 翻译，符合“主题/文案与 UI 分离”。

---

## 1. 核心生命周期（`proxy_core.rs` / `system_proxy.rs` / `core_manager.rs`）

| # | 严重度 | 问题 | 状态 |
| - | ------ | ---- | ---- |
| 1 | 高 | `stop()` 持有 `running` 锁执行最长 5 秒的 `terminate_core`，而 `status()` 每 2 秒轮询同一把锁，阻塞异步 worker。 | **已修复**：先在锁内 `take()`，释放锁后再优雅终止。 |
| 2 | 高 | 启动过程中并发 `stop()` 看到 `None` 直接返回，随后启动流程仍把子进程写回，造成进程/TUN/nftables 泄漏。 | **已修复**：新增 `stop_generation`，`stop()` 在同一把锁内自增；启动在安装子进程前于同一把锁内校验代次，不一致则终止子进程并返回“被取消”。 |
| 3 | 中 | 设置保存、Dashboard TUN/LAN、系统代理开关在 UI 线程同步执行 `apply_settings`/`start`/`stop`，会冻结界面。 | **已修复**：连接卡片、Proxy Modes、Xray/sing-box 设置面板、代理页引擎切换、系统代理开关全部改为 `spawn_forever` + `spawn_blocking`，busy 状态覆盖整个操作。 |
| 4 | 中 | 切换节点失败后数据库仍保存新节点，Proxies 高亮与实际出口不一致。 | **已修复**：Proxies 点击与后台 failover 均先记录旧选择，失败时回滚；failover 先持久化新节点再切换，失败回滚。 |
| 5 | 中 | `set_system_proxy_enabled(true)` 在 `enable` 失败后仍保持“已开启”。 | **已修复**：失败时恢复原子开关与 `system_proxy_applied`。 |
| 6 | 中 | `restore()` 即使部分 `gsettings set` 失败也删除备份，永久丢失用户原始代理配置。 | **已修复**：仅在全部恢复成功时删除备份，失败保留以便重试。 |
| 7 | 中 | 生成的 core 配置（含节点凭据）默认 0644、runtime 目录 0755。 | **已修复**：runtime 目录 0700，配置与日志 0600（Unix）。 |
| 8 | 中 | `core_log()` 每次读取整个日志再截取尾部，Logs 页轮询会重复分配大内存。 | **已修复**：`seek` 到 `len - 256 KiB` 后只读取尾部。 |
| 9 | 中 | `foreign_core()` 把任何命令行里带配置路径的进程（编辑器、`tail`）当成正在运行的 core。 | **已修复**：要求 `/proc/<pid>/exe` 或 argv[0] 的 basename 等于 `xray` / `sing-box`。 |
| 10 | 中 | core 下载无超时、无大小上限，且直接写入最终路径，失败可能留下截断的可执行文件。 | **已修复**：120 秒超时、256 MiB 上限、先写 `.partial` 再原子 `rename`。 |
| 11 | 低 | `remove_install` 先删数据库行再删目录，删目录失败会留下 UI 看不到的孤儿目录。 | **已修复**：先删目录，成功后再删数据库行。 |
| 12 | 低 | `enable`/`restore` 无并发保护，两个调用可能把应用自己的回环代理当成“原始配置”备份。 | **已修复**：静态 `Mutex` 串行化，内部使用 `restore_locked` 避免自死锁。 |
| 13 | 中 | 崩溃后遗留的 `system-proxy-backup.json` 不会在启动时恢复。 | **保留**：多窗口场景下，第二个窗口启动时恢复会破坏第一个窗口正在使用的代理。恢复仍由 `stop()`/窗口关闭/核心自行退出路径完成。 |
| 14 | 中 | `bind_free_port` 探测后释放端口，存在被抢占窗口。 | **保留**：彻底修复需要持有 socket 直到 core 启动或重试整个启动流程，改动面较大；现有逻辑已校验 core 存活与端口监听。 |

---

## 2. 订阅、数据库与解析

| # | 严重度 | 问题 | 状态 |
| - | ------ | ---- | ---- |
| 1 | 高 | 订阅刷新把 HTTP 200 的登录/过期页面直接写入 `raw_config`，零节点也会覆盖可用订阅。 | **已修复**：非空 payload 解析出 0 个节点时拒绝写入并报错，保留旧 payload。 |
| 2 | 中 | 缺少 `subscription-userinfo` 头时把流量/到期覆盖为 0/None。 | **已修复**：字段改为 `Option`，SQL 用 `COALESCE` 保留旧值；逐字段处理。 |
| 3 | 中 | `node_test_results` 不清理已消失节点的行，URL 变更也不清理。 | **已修复**：刷新时按新节点 key 集合删除过期行；URL 变更时删除该订阅全部测试结果。 |
| 4 | 中 | 节点 key 只含协议/名称/地址，不含端口，同主机不同端口会碰撞。 | **保留**：修改 key 格式会使现有数据库中的节点选择全部失效（设计上会回退到第一个节点）。作为后续迁移项处理。 |
| 5 | 中 | `response.text()` 无大小上限。 | **已修复**：流式读取，上限 16 MiB，并拒绝非 UTF-8。 |
| 6 | 低 | `is_proxy_uri` 不含 `https://`。 | **保留**：订阅正文里的 `https://` 更可能是普通网页链接；配置构建器虽支持 `https` 协议名，但把它当代理链接可能产生伪节点。 |
| 7 | 低 | 带 BOM 或换行的 base64 订阅解析为 0 节点。 | **已修复**：解码前去除 BOM 与所有空白。 |
| 8 | 低 | vmess JSON 的 `type`（TCP header 混淆）被当成传输层，`net: tcp, type: http` 被识别为 `http`。 | **已修复**：vmess JSON 只使用 `net`/`network` 作为传输层，并新增回归测试。 |
| 9 | 低 | 自动更新循环在整轮开始前只读一次 engine，切换核心后可能用旧 engine 格式保存。 | **已修复**：每个订阅刷新前重新读取 engine 与端口。 |
| 10 | 低 | “可用节点数”恒等于节点总数。 | **已修复**：`statistics` 现在按 engine 过滤计算 usable count。 |
| 11 | 低 | `create_failover_group` 文档自相矛盾。 | **已修复**：删除过时段落。 |
| 12 | 低 | schema 迁移逐条自动提交并用英文错误文本判断“列已存在”，崩溃后可能半迁移。 | **已修复**：单事务 + `PRAGMA table_info` 检查列是否存在。 |
| 13 | 低 | `NO.1-日本` 被解析为挪威（`NO`）。 | **已修复**：点号不再作为国家代码边界，`NO.1` 不匹配；`NO-01` 仍可识别。 |
| 14 | 低 | 启动时格式修复静默吞掉数据库读取错误。 | **已修复**：记录日志后返回。 |

---

## 3. 配置生成（`xray_config.rs` / `sing_box_config.rs` / 设置校验）

| # | 严重度 | 问题 | 状态 |
| - | ------ | ---- | ---- |
| 1 | 高 | 裸 IPv6 DNS（`2001:4860:4860::8888`）被按最后一个冒号拆成非法 host/port，sing-box 拒绝启动。 | **已修复**：先按 `IpAddr` 识别 IPv6，再处理 host/port。 |
| 2 | 高 | Xray JSON 的 `packetEncoding: "packet"` 原样写入 sing-box，`packet` 不是合法值。 | **已修复**：统一映射 `packet` → `packetaddr`，空值不写。 |
| 3 | 中 | `sniff_override` 已保存/展示但生成配置时未使用。 | **已修复**：启用时写入 `sniff` action 的 `override_destination`。 |
| 4 | 中 | FakeDNS 池大小可大于 CIDR 容量，Xray 启动时报 “LRU size is bigger than subnet size”。 | **已修复**：按 `2^(32-prefix)` 校验。 |
| 5 | 中 | sing-box `global` 模式下 DNS 仍应用 CN 本地解析规则，与全量代理矛盾。 | **已修复**：仅 `rules` 模式生成 bypass 规则。 |
| 6 | 中 | sing-box 自定义规则只检查 token 数，`10.0.0.0/33`、`1.1.1.1:443` 可保存为非法规则。 | **已修复**：保存与生成都校验 IP/CIDR/域名。 |
| 7 | 中 | full Xray JSON 订阅的测试 core 不应用 mux/fragment/sockopt，测试结果可能偏乐观。 | **已修复**：`prepare_test_config` 同样应用 mux/fragment/sockopt。 |
| 8 | 中 | full JSON 订阅加 TUN 后，仅加 53 端口规则，其余 TUN 流量可能落到第一个（可能是 direct）出站。 | **已修复**：追加低优先级规则，将 TUN 入站路由到代理出站。 |
| 9 | 低 | IPv6 TUN 网关下的 Local DNS 未被判为“隧道内”，可能回环。 | **已修复**：`fc00::1/64` 前缀判断。 |
| 10 | 低 | 端口回退值仍可能与另一端口相同。 | **已修复**：回退时保证与另一端口不同。 |
| 11 | 低 | 未启用 LAN 时仍强制 LAN 端口 != mixed 端口，无法把 mixed 设为 2090。 | **已修复**：仅在启用 LAN 时校验；加载时仍保留合理默认值。 |
| 12 | 低 | TUN 接口名只校验空白，超过 15 字节或含非法字符会导致启动失败。 | **已修复**：限制 1–15 字符与合法字符集（Xray 允许空名）。 |
| 13 | 低 | Xray 域名校验无长度上限。 | **已修复**：总长 253、单标签 63。 |
| 14 | 低 | `transport_from_parts` 两个参数完全未使用。 | **已修复**：删除死参数。 |
| 15 | 低 | 两个设置模块的 `is_known` / `parse_bool` / `is_domain_name` 重复。 | **保留**：跨模块提取公共 helper 会扩大改动面，且两模块保持独立是现有架构约束；记录为后续重构项。 |
| 16 | 低 | 修改 `tun_stack` 会重启运行中的 Xray，但该字段从不写入 Xray 配置。 | **已修复**：`requires_core_restart` 忽略 `tun_stack`。 |
| 17 | 低 | `select_proxy_uri` 接受 Xray 26 已移除的 quic/http 节点，测试 core 可能无法加载。 | **已修复**：无显式选择时只选第一个可构建节点；测试 core 明确拒绝不可构建节点；主配置仍保留“跳过节点并回退 + 警告”的既有行为。 |

---

## 4. Proxies / Failover / Dashboard / Network

| # | 严重度 | 问题 | 状态 |
| - | ------ | ---- | ---- |
| 1 | 高 | 自动 failover 切换前未持久化新节点，重启回退会重新启动旧 primary。 | **已修复**：切换前持久化，失败回滚。 |
| 2 | 高 | Dashboard 启停 core 同步阻塞 UI。 | **已修复**：异步 + `spawn_blocking`。 |
| 3 | 中 | Dashboard 从任意运行中的 core 取 SOCKS 端口，可能把别的订阅/节点的结果算到当前节点。 | **已修复**：与 Network 页一致，core 不服务当前节点时改用临时 core。 |
| 4 | 中 | Dashboard 把 `latency_ms = NULL` 当成失败，而仅做过 exit/speed/IPPure 的行本来就无延迟。 | **已修复**：只依据 `latency_failed`。 |
| 5 | 中 | Failover group test 使用组件作用域 `spawn`，离开页面会中断并遗留 “Testing...” 标记。 | **已修复**：改为 `spawn_forever`。 |
| 6 | 中 | Failover 后台 worker 在结果被重置后仍会继续启动剩余临时 core。 | **已修复**：增加 `AtomicBool` 取消标志，逐节点检查。 |
| 7 | 中 | Proxies 引擎切换在 UI 线程同步 `select_core`（最长 5 秒）。 | **已修复**：整体移入 `spawn_forever` + `spawn_blocking`。 |
| 8 | 中 | 测速失败后仍显示上一次持久化的上传速度。 | **已修复**：失败时清空 live 与数据库中的下载/上传值；上传缺失时移除 live 值。 |
| 9 | 低 | 节点卡片 key 使用 `subscription_id-index`，刷新重排后会复用错卡片。 | **已修复**：改用稳定 `subscription_node_key`。 |
| 10 | 低 | 后台 failover DNS 固定使用默认 provider，与手动测试可能给出不同结论。 | **已修复**：把用户选择的 provider 传入后台循环。 |
| 11 | 中 | 同一节点并发测试无 run identity，批次测试与单卡测试会互相清除 spinner/结果。 | **保留**：需要引入 per-node run id/引用计数，涉及 Proxies、Dashboard、Failover 三处调度；当前已有 busy 限制降低概率。记录为后续重构项。 |
| 12 | 低 | 三个 2 秒 core 状态轮询循环重复。 | **保留**：功能一致，抽公共 hook 属纯重构，本次不做。 |

---

## 5. 设置页与 i18n

| # | 严重度 | 问题 | 状态 |
| - | ------ | ---- | ---- |
| 1 | 中 | sing-box 设置面板 `persist()` 在 busy 时静默丢弃修改，且多数控件未禁用。 | **保留**：逐个控件加 `disabled` 改动面大；后续统一为表单级只读遮罩。 |
| 2 | 中 | `apply_settings` 返回硬编码英文状态，中文界面显示英文。 | **保留**：需要把服务层消息改为翻译 key 或返回结构化结果，涉及两个引擎的持久化路径。 |
| 3 | 中 | “Auto redirect” 可在 “Auto route” 关闭时启用，但生成时被静默忽略。 | **保留**：需要在 UI 增加联动禁用与提示。 |
| 4 | 中 | Core Management 的下载/刷新/geodata 错误字符串未走 i18n。 | **保留**：错误来自下载器，后续统一错误 key。 |
| 5 | 中 | 测速并发默认值代码为 15，DESIGN 写 8。 | **已处理**：以代码为准，DESIGN 更新为 15。 |
| 6 | 中 | 端口输入非法时静默返回，界面无提示。 | **已修复**：显示“请输入 1–65535 的有效端口”。 |
| 7 | 中 | 删除 core 在 UI 线程执行 SQLite 删除与递归删目录。 | **已修复**：`spawn_forever` + `spawn_blocking`。 |
| 8 | 中 | 设置保存同步重启 core，阻塞运行时。 | **已修复**：Xray/sing-box 面板均改为 `spawn_blocking`。 |
| 9 | 低 | 多个目录存在同名英文 key，后加载的目录会覆盖先前的翻译。 | **保留**：需要 key 命名空间，属较大规模 i18n 重构。 |
| 10 | 低 | `"(Arch only)"`、`"Preview"` 等字面量未走 i18n。 | **保留**：不影响功能；Arch 分支保持不变。 |
| 11 | 低 | IPPure 旧文案翻译已成为死条目。 | **已修复**：删除旧条目，新增风险/类型/属性翻译。 |
| 12 | 低 | `no_catalog_entry_is_empty` 测试漏掉 `failover::MESSAGES`。 | **已修复**：加入测试列表。 |
| 13 | 低 | Preferences 保存失败被忽略，开关可能显示未持久化状态。 | **保留**：需要统一偏好设置错误提示。 |
| 14 | 低 | 订阅刷新错误文本直接拼进中文提示。 | **保留**：服务层错误 key 化后统一处理。 |
| 15 | 低 | `database.subscriptions().unwrap_or_default()` 把读库失败显示成“没有订阅”。 | **已修复**：显示“无法加载订阅: <error>”。 |

---

## 6. 代码规范整理（不影响功能）

- 删除 Network 页整段注释掉的 IPPure 旧实现。
- 统一 `NetworkTestUi` 增加 `ip_provider`，所有调用点显式传递 provider，避免隐式默认。
- 统一 `spawn_forever` 用于跨页面结果/后台任务，组件作用域 `spawn` 仅保留在短生命周期 UI 操作。
- `cargo fmt` 全量格式化；`cargo clippy --all-targets` 无警告；`cargo test` 294 项通过。
- Arch Linux 分支（`is_arch_linux`、FakeDNS 授权、Arch packaging）未删除、未改变语义。

---

## 7. 验证

```text
cargo fmt --all -- --check   # 通过
cargo clippy --all-targets   # 无警告
cargo test                   # 299 passed
```

新增/更新的关键测试：

- `IpCheckProvider` 值往返。
- 订阅 payload 0 节点拒绝写入（通过统计门禁）。
- `subscription-userinfo` 缺失字段保持 `None`。
- base64 BOM/空白解码。
- vmess `type` 不再被当作传输层。
- 国家代码点号边界（`NO.1-日本` → 日本）。
- 可用节点数按 engine 过滤。
- 数据库迁移幂等（已有 schema 重建测试覆盖）。
- Xray 测试 core 的 mux/fragment/sockopt 应用。
- FakeDNS 池容量校验、sing-box 端口/规则/TUN 名校验。
