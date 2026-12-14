import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

const repo = fileURLToPath(new URL('../../', import.meta.url))
const source = join(repo, 'website/src')

const topics = {
  start: { '工作台': 'workbench', '工具箱': 'tools', '模型管理': 'models' },
  database: {
    '数据库': 'database',
    '数据传输': 'transfer',
    'SQL 转储、维护和查询': 'sql',
    'Chat2DB 查询侧栏': 'chat2db',
    'SQLite 本地文件': 'sqlite',
    'MySQL / MariaDB 右键操作': 'mysql',
    'PostgreSQL 右键操作': 'postgresql',
    'Redis 右键操作': 'redis',
    'MongoDB 右键操作': 'mongodb',
    '文档与键值编辑': 'editing',
  },
  api: { 'API': 'api' },
  privacy: { '数据与联网': 'storage' },
}

function links(group: keyof typeof topics) {
  return Object.entries(topics[group]).map(([text, slug]) => ({ text, link: '/docs/' + slug }))
}

export const sidebar = [
  { text: '开始使用', items: [{ text: '安装与快速上手', link: '/docs/' }, ...links('start')] },
  { text: '数据库', items: links('database') },
  { text: 'API 调试', items: [...links('api'), { text: '请求、断言和集合', link: '/docs/requests' }] },
  { text: '数据与隐私', items: links('privacy') },
]

export function prepareGuides() {
  const dest = join(source, 'docs')
  const media = join(source, 'public/media')
  mkdirSync(dest, { recursive: true })
  mkdirSync(media, { recursive: true })
  for (const image of ['devkit-workspace.png', 'devkit-workspace.zh-CN.png']) {
    copyFileSync(join(repo, 'docs/screenshots', image), join(media, image))
  }
  copyFileSync(join(repo, 'assets/devkit.png'), join(media, 'devkit.png'))

  const read = (name: string) => readFileSync(join(repo, 'docs', name), 'utf8').replaceAll('\r\n', '\n')
  const usage = read('USAGE.md')
  const chapters = new Map(Object.values(topics).flatMap(group => Object.entries(group)))
  const headings = [...usage.matchAll(/^#{2,3} (.+)$/gm)]
  for (const [i, heading] of headings.entries()) {
    const title = heading[1]
    const slug = chapters.get(title)
    if (!slug) throw new Error('请为新增或重名的使用指南章节设置独立路径：' + title)
    const chapter = usage.slice(heading.index, headings[i + 1]?.index)
    const content = chapter.replace(/^#{2,3} /, '# ').replaceAll('](API.md)', '](./requests.md)')
    writeFileSync(join(dest, slug + '.md'), content)
    chapters.delete(title)
  }
  if (chapters.size) throw new Error('使用指南缺少章节：' + [...chapters.keys()].join('、'))
  writeFileSync(join(dest, 'requests.md'), read('API.md'))
}
