# RetroBox 官网部署 v1.0

## 本地预览

直接用浏览器打开 [index.html](index.html)。页面使用原生 HTML、CSS 和 JavaScript，无需安装依赖。若需要模拟托管，在仓库根目录运行 `python3 -m http.server 8080 --bind 127.0.0.1 --directory docs`，打开 [本地首页](http://127.0.0.1:8080/)。

## 发布到 GitHub Pages

1. 将网页、截图和 [Pages 工作流](../.github/workflows/pages.yml) 合入 GitHub 的 main 分支。
2. 在仓库 Settings → Pages → Build and deployment 中将 Source 选为 GitHub Actions。
3. 在 Actions → RetroBox Pages 中选择 Run workflow，指定 main 并运行。后续更新也需要手动运行。
4. 从任务的 github-pages 环境打开发布地址。当前地址为 [RetroBox 项目站点](https://oneincase.github.io/RetroBox/)。检查导航、手机菜单、截图切换、源码和版本入口。

工作流只复制 index.html、site.css、site.js 和 screenshots 目录下明确列出的 9 张 PNG。请勿将内部截图放入这个目录。所有站内资源使用相对路径，兼容项目子目录。

## 内容维护

- 调整首页版本号、支持系统和获取方式时，同步核对 README 和 GitHub Releases。更新候选版时，同时替换首页版本标记、下载区、样式/脚本版本参数（当前为 `?v=rc2-1`）及 README 的下载链接。核对全端七项分发包（桌面六包 + Android 官方签名 APK）的文件名、架构与大小，确认链接指向本次发布的文件；Android 卡片同时保留 `android.yml` 工作流与源码指南入口。
- 平台分组、核心名称、搜索别名和截图名称在 [site.js](site.js) 中维护。新增截图时还需同步更新 Pages 工作流的复制列表。新增平台时核对应用平台配置和页面中显示的总数。修改样式或脚本后更新 HTML 中对应的资源版本参数。
- 替换截图时保持 16∶9 比例，避免展示个人路径、账号或凭据。


## 交互回归

- 使用方向键、掌机按键和触屏左右滑动切图，确认首屏、截图区与大图内容保持一致。X 切换网页滤镜，Y 更换掌机配色。网页效果不会修改桌面应用设置。
- 切换月夜与黄昏，检查暂停按钮与系统减少动态效果设置。小屏下确认按键不会挡住掌机或下载入口。
- 选择掌机分类后搜索 PSV，再用无匹配的词检查空结果恢复。确认搜索框输入 X 或 Y 时不会触发掌机快捷键。
- 确认 README 官网徽章及主截图指向 Pages 首页，下载徽章直达下载区。
