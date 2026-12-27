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

- 调整首页版本号、支持系统和获取方式时，同步核对 README 和 GitHub Releases。更新候选版时，同时替换首页版本标记、下载区、样式表版本参数及 README 的下载链接。核对六个安装包的文件名、架构与大小，确认链接指向本次发布的文件。
- 平台分组与截图名称在 [site.js](site.js) 中维护。新增截图时还需同步更新 Pages 工作流的复制列表。新增平台时核对应用平台配置和页面中显示的总数。
- 替换截图时保持 16∶9 比例，避免展示个人路径、账号或凭据。
