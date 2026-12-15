# 更新日志

## v0.1.3

### 修复

- WebView2 崩溃或挂起时自动检测并重启恢复，减少白屏与无响应
- 截图窗口构建失败时自动重试一次，避免连续截图偶发失败
- 检查更新增加超时与错误处理，网络异常时不再长时间挂起
- 修正版本号比较的边界判断，避免误报可更新版本
- 修复远程剪贴板（如 GameViewer）把 UTF-8 字节写入 CF_UNICODETEXT 导致的乱码，覆盖奇数长度与含标点、emoji 的文本，并同步修复 HTML 字段
- 修复 Windows 临时中转粘贴沿用陈旧目标窗口的问题：主窗口每次显示时刷新粘贴目标，并过滤任务栏等 shell 窗口
- 修复单击条目即累加多选的问题：单击改为单选，Ctrl/Cmd/Shift+点击才追加多选
- 修复主快捷键注册失败回退 Alt+V 时未写回设置且无提示的问题
- 修复托盘操作失败提示直接显示错误码的问题
- 修复粘贴后短时间内新复制可能被抑制窗口丢弃的问题，按剪贴板序列号与内容类型判定
- 修复发布流水线提取更新日志时对无后缀版本标题失效的问题

### 变更

- 数据库启用 WAL 与 NORMAL 同步，降低监控写入时的界面卡顿
- 升级 rusqlite、sha2、windows-sys 与 GitHub Actions 依赖

### 安装

- macOS（Apple Silicon）：下载 `.dmg` 并拖入 Applications。首次打开若被系统拦截，请在“系统设置 → 隐私与安全性”中放行，或执行 `xattr -dr com.apple.quarantine /Applications/uClipboard.app`
- Windows：下载 `x64-setup.exe` 运行安装
- 从 v0.1.2 覆盖安装，历史记录与设置保留

**完整对比**：[v0.1.2...v0.1.3](https://github.com/pigstrong9/uClipboard/compare/v0.1.2...v0.1.3)

## v0.1.2 - 剪贴板兼容性与发布流程

### 新增

- 文本首尾空格自动去除开关，可按习惯开关粘贴内容的前后空白
- 右键菜单支持忽略来源应用并自动加入忽略名单，减少重复复制同一来源
- 主窗口按显示器工作区自适应尺寸，多屏与缩放环境下不再越界

### 修复

- 修复 UTF-8 文本被误读为 UTF-16 导致的剪贴板乱码
- 用唯一窗口标签修复连续截图时无法创建窗口的问题
- 修复 Alt+V 唤起后菜单模式吞掉滚轮与方向键的问题
- 发布流水线收敛为仅构建 macOS arm64 dmg 与 Windows NSIS exe，不再产出 msi/deb/rpm
- 发布时自动生成更新日志，Release 正文与 latest.json 的 notes 保持同步
- macOS 安装包改用开发证书签名，修复此前 CI 产物未签名、下载后被提示“已损坏”无法启动的问题

### 安装

- macOS（Apple Silicon）：下载 `.dmg` 并拖入 Applications。首次打开若被系统拦截，请在“系统设置 → 隐私与安全性”中放行，或执行 `xattr -dr com.apple.quarantine /Applications/uClipboard.app`
- Windows：下载 `x64-setup.exe` 运行安装
- 从 v0.1.1 覆盖安装，历史记录与设置保留

**完整对比**：[v0.1.1...v0.1.2](https://github.com/pigstrong9/uClipboard/compare/v0.1.1...v0.1.2)

## v0.1.1 - Windows 剪贴板识别与多屏截图

### 修复

- 接回 Windows 剪贴板所有者识别，避免复制来源判断失效
- 修复混合缩放双屏截图错位与 macOS 旧系统崩溃
- 完善 macOS 支持：权限、焦点、粘贴行为与双屏截图
- 消除截图黑屏闪烁，修复呼出时视图状态残留

**完整对比**：[v0.1.0...v0.1.1](https://github.com/pigstrong9/uClipboard/compare/v0.1.0...v0.1.1)

## v0.1.0 - 首个公开版本

### 新增

- 剪贴板历史：文本 / 图片 / 文件三类记录，支持搜索、收藏、置顶
- 多选与临时中转窗口，双击自动粘贴
- Alt+V 全局快捷键唤起，支持从主窗口与中转卡片粘贴
- 区域截图与快捷键录制
- 设置与隐私：来源应用忽略、界面主题、数据本地存储
- macOS / Windows 双平台支持

### 修复

- 加固粘贴按键、轮询与安全配置
- 合并大图时保持界面响应
- 中转窗口粘贴无闪烁
