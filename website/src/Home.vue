<script setup lang="ts">
import { computed, ref } from 'vue'
import { useData } from 'vitepress'
import { BookOpen, Braces, Database, Download, Expand, Globe, Plus, X } from '@lucide/vue'

const { lang } = useData()
const en = computed(() => lang.value === 'en-US')
const home = computed(() => en.value ? '/en/' : '/')
const docs = computed(() => home.value + 'docs/')
const repo = 'https://github.com/kse-music/dev-kit'
const releases = repo + '/releases'
const image = computed(() => '/media/devkit-workspace' + (en.value ? '' : '.zh-CN') + '.png')
const zoom = ref<HTMLDialogElement>()
const active = ref(0)
const spaces = computed(() => [
  {
    icon: Braces,
    name: en.value ? 'Developer tools' : '开发工具',
    description: en.value
      ? 'Format a JSON response, compare two revisions or convert YAML to JSON. Preview Markdown and Mermaid diagrams as you type.'
      : '把接口响应整理成易读的 JSON，比较两版文本，或将 YAML 转成 JSON。编写 Markdown 和 Mermaid 时，预览会随输入更新。',
    link: en.value ? '#tools' : 'tools.html',
    file: 'product.json',
  },
  {
    icon: Database,
    name: en.value ? 'Databases' : '数据库管理',
    description: en.value
      ? 'Inspect tables, query rows and review edits before submitting them. Connect to MySQL, PostgreSQL, SQLite, Redis, MongoDB and more.'
      : '浏览表结构、编写查询，核对暂存的行编辑后再提交。支持 MySQL、PostgreSQL、SQLite、Redis、MongoDB 等 11 种数据库和数据服务。',
    link: en.value ? '#database' : 'database.html',
    file: 'catalog.sql',
  },
  {
    icon: Globe,
    name: en.value ? 'API testing' : 'API 调试',
    description: en.value
      ? 'Reuse environment variables across requests, check a response with JSONPath or XPath, then run a collection and review the results.'
      : '在多个请求间复用环境变量，用 JSONPath 或 XPath 断言检查响应，再批量执行请求并查看每项结果。',
    link: en.value ? '#api' : 'requests.html',
    file: 'GET /products/42',
  },
])
const faqs = computed(() => en.value ? [
  ['Which download should I choose?', 'On Windows x64, use the installer or the portable ZIP. For macOS, choose the DMG for Intel or Apple Silicon. Linux x64 releases can include DEB, AppImage and tar.gz packages. Check the assets on each release for availability.'],
  ['Can I use DevKit offline?', 'Formatting, text comparison and conversion work locally. Remote databases, HTTP requests, remote models, linked images and update checks need network access.'],
  ['Where are my drafts and passwords stored?', 'The local workspace.sqlite3 file stores drafts and settings. Saved passwords, JWT drafts and API history are stored in plaintext. Keep this file and its backups private.'],
  ['Can I bring existing API collections?', 'DevKit imports and exports Talend v6, Postman v2.1, OpenAPI 3.1 and HAR 1.2. Review imported assertions and supply any missing authentication details before sending a request.'],
] : [
  ['应该下载哪个安装包？', 'Windows x64 可选安装器或便携 ZIP。macOS 请按 Intel 或 Apple Silicon 选择 DMG。Linux x64 可选 DEB、AppImage 或 tar.gz。各版本的平台支持以发布页附件为准。'],
  ['可以离线使用吗？', '格式化、文本比较和格式转换都在本机完成。访问远程数据库、发送 HTTP 请求、使用远程模型、加载外部图片和检查更新时需要联网。'],
  ['草稿和密码保存在哪里？', '工作区数据保存在本机的 workspace.sqlite3 文件中。已保存的密码、JWT 草稿和 API 历史等会以明文保存，请妥善保管工作区文件及备份。'],
  ['已有的 API 集合能导入吗？', '支持导入和导出 Talend v6、Postman v2.1、OpenAPI 3.1 和 HAR 1.2。导入后请核对断言并补齐必要的认证信息，再发送请求。'],
])
</script>

<template>
  <main class="product">
    <section class="hero" aria-labelledby="headline">
      <svg class="waves" viewBox="0 0 1600 840" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="spectrum">
            <stop stop-color="#5860ff" />
            <stop offset=".34" stop-color="#167aff" />
            <stop offset=".65" stop-color="#0095ff" />
            <stop offset="1" stop-color="#20e5ff" />
          </linearGradient>
          <g id="ribbon">
            <path v-for="i in 42" :key="i"
              :d="`M-35 ${125+i*6} C225 ${220-i*3} 130 ${630+i*5} 690 515 S1270 ${205+i*10} 1635 ${110+i*5}`" />
          </g>
        </defs>
        <use href="#ribbon" class="haze" />
        <use href="#ribbon" />
      </svg>
      <h1 id="headline" v-if="en">A local-first <span>developer workbench</span></h1>
      <h1 id="headline" v-else>本地优先的<span>开发者工作台</span></h1>
      <p class="lead">{{ en ? 'Format code, manage databases and test APIs in one desktop app.' : '在一个桌面应用里，处理代码和文本、管理数据库、调试 API。' }}</p>
      <div class="actions">
        <a class="action primary" :href="releases">
          <Download :size="19" /> {{ en ? 'Download DevKit' : '下载 DevKit' }}
        </a>
        <a class="action secondary" :href="docs">
          <BookOpen :size="19" /> {{ en ? 'Quick start' : '快速上手' }}
        </a>
      </div>
      <button class="screenshot" :aria-label="en ? 'Enlarge DevKit screenshot' : '放大查看 DevKit 工作台'" @click="zoom?.showModal()">
        <img :src="image" width="1920" height="1176" fetchpriority="high" :alt="en ? 'DevKit toolbox and start page' : 'DevKit 工具箱和起始页'" />
        <span class="expand"><Expand :size="19" /></span>
      </button>
      <dialog ref="zoom" :aria-label="en ? 'DevKit screenshot' : 'DevKit 工作台截图'" @click.self="zoom?.close()">
        <button autofocus :aria-label="en ? 'Close' : '关闭'" @click="zoom?.close()"><X /></button>
        <img v-if="zoom" :src="image" :alt="en ? 'DevKit Tools workspace' : 'DevKit 工具工作区'" />
      </dialog>
    </section>

    <section class="workspaces wrap" id="workspaces" aria-labelledby="work-title">
      <h2 id="work-title">{{ en ? 'Three workspaces, one workflow' : '三个工作区，一次联调' }}</h2>
      <div class="explorer">
        <div class="space-list">
          <button v-for="(space, i) in spaces" :key="space.file" :aria-pressed="active === i" aria-controls="sample" @click="active = i">
            <component :is="space.icon" :size="22" />
            {{ space.name }}
          </button>
          <div class="details" aria-live="polite">
            <p>{{ spaces[active].description }}</p>
            <a :href="docs + spaces[active].link"><BookOpen :size="17" />{{ en ? 'Read the guide' : '查看使用指南' }}</a>
          </div>
        </div>
        <div id="sample" class="sample" aria-live="polite">
          <div class="file">
            <component :is="spaces[active].icon" :size="17" /> {{ spaces[active].file }}
            <span>{{ en ? 'Example' : '示例' }}</span>
          </div>
          <div v-if="active === 0" class="code">
            <pre>{"id":42,"name":"Studio","stock":18}</pre>
            <hr />
            <pre>{
  <b>"id"</b>: <em>42</em>,
  <b>"name"</b>: <i>"Studio"</i>,
  <b>"stock"</b>: <em>18</em>
}</pre>
          </div>
          <div v-else-if="active === 1" class="code">
            <pre><b>SELECT</b> id, name, stock
<b>FROM</b> products
<b>WHERE</b> id = <em>42</em>;</pre>
            <hr />
            <table>
              <thead><tr><th>id</th><th>name</th><th>stock</th></tr></thead>
              <tbody><tr><td>42</td><td>Studio</td><td>18</td></tr></tbody>
            </table>
          </div>
          <div v-else class="code">
            <pre><i>200 OK</i>    application/json

{<b>"id"</b>:<em>42</em>,<b>"name"</b>:<i>"Studio"</i>,<b>"stock"</b>:<em>18</em>}</pre>
            <hr />
            <pre><i>✓</i>  Status      <em>200</em>
<i>✓</i>  $.stock     <em>18</em></pre>
          </div>
        </div>
      </div>
    </section>

    <section class="faq wrap" id="faq" aria-labelledby="faq-title">
      <h2 id="faq-title">{{ en ? 'Common questions' : '常见问题' }}</h2>
      <div>
        <details v-for="[question, answer] of faqs" :key="question">
          <summary>{{ question }}<Plus :size="20" /></summary>
          <p>{{ answer }}</p>
        </details>
      </div>
    </section>
  </main>
  <footer class="end">
    <div class="wrap">
      <a :href="home" class="brand"><img src="/media/devkit.png" width="28" height="28" alt="" />DevKit</a>
      <a :href="docs + 'storage.html'">{{ en ? 'Data and privacy' : '数据与隐私' }}</a>
      <a :href="releases">{{ en ? 'Releases' : '版本发布' }}</a>
      <a :href="repo + '/issues'">{{ en ? 'Feedback' : '问题反馈' }}</a>
      <a :href="repo + '/blob/main/LICENSE'">MIT License</a>
    </div>
  </footer>
</template>
