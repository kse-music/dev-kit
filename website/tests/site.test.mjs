import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'

const root = new URL('../dist/', import.meta.url)
const files = new Set(readdirSync(root, { recursive: true }).map(path => path.replaceAll('\\', '/')))
const pages = new Map([...files].filter(file => file.endsWith('.html')).map(file => [
  file, readFileSync(new URL(file, root), 'utf8'),
]))

function checkTarget(href, from) {
  const url = new URL(href, 'https://local.test/' + from)
  if (url.origin !== 'https://local.test') return
  const path = decodeURIComponent(url.pathname.replace(/\/$/, '/index.html').slice(1))
  assert.ok(files.has(path), `${from} links to missing file ${path}`)
  if (url.hash) {
    const id = decodeURIComponent(url.hash.slice(1))
    assert.ok(pages.get(path)?.includes(`id="${id}"`), `${from} links to missing anchor ${href}`)
  }
}

test('Both home pages render the correct screenshot and a release link without JavaScript', () => {
  for (const [page, lang, image] of [
    ['index.html', 'zh-CN', 'devkit-workspace.zh-CN.png'],
    ['en/index.html', 'en-US', 'devkit-workspace.png'],
  ]) {
    const html = pages.get(page)
    assert.ok(html.includes(`<html lang="${lang}"`))
    assert.match(html, /<h1[^>]*>.+?<\/h1>/)
    assert.ok(html.includes(`src="/media/${image}"`))
    assert.match(html, /<a [^>]*class="action primary"[^>]*href="https:\/\/github\.com\/kse-music\/dev-kit\/releases"/)
    assert.deepEqual(readFileSync(new URL('media/' + image, root)),
      readFileSync(new URL('../../docs/screenshots/' + image, import.meta.url)))
  }
})

test('All local navigation links, anchors and page assets resolve in the static output', () => {
  for (const [file, html] of pages) {
    for (const [, href] of html.matchAll(/<(?:a|img|link|script)\b[^>]*?\b(?:href|src)="([^"]+)"/g)) {
      checkTarget(href, file)
    }
  }
})

test('Local search covers the guides and every search result opens an existing section', async () => {
  for (const locale of ['root', 'en']) {
    const file = [...files].find(path => path.includes('/@localSearchIndex' + locale + '.'))
    assert.ok(file, `Missing search index for ${locale}`)
    const index = JSON.parse((await import(new URL(file, root))).default)
    const urls = Object.values(index.documentIds)
    for (const href of urls) checkTarget(href, file)
    const prefix = locale === 'root' ? 'docs/' : 'en/docs/'
    for (const page of pages.keys()) {
      if (!page.startsWith(prefix)) continue
      const path = '/' + page.replace(/index\.html$/, '')
      assert.ok(urls.some(url => url.split('#')[0] === path), `Not searchable: ${path}`)
    }
  }
})
