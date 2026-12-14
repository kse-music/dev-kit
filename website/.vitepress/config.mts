import { defineConfig } from 'vitepress'
import { prepareGuides, sidebar } from './guides.mts'

prepareGuides()

const repo = 'https://github.com/kse-music/dev-kit'

export default defineConfig({
  title: 'DevKit',
  description: '本地优先的开发者桌面工作台，提供开发工具、数据库管理和 API 调试。',
  srcDir: 'src',
  outDir: 'dist',
  appearance: 'dark',
  head: [['link', { rel: 'icon', type: 'image/png', href: '/media/devkit.png' }]],
  locales: {
    root: {
      label: '简体中文', lang: 'zh-CN',
      themeConfig: {
        nav: [
          { text: '产品功能', link: '/#workspaces' },
          { text: '使用文档', link: '/docs/' },
          { text: '常见问题', link: '/#faq' },
        ],
        sidebar: { '/docs/': sidebar },
        outline: { label: '本页内容', level: [2, 3] },
        docFooter: { prev: '上一页', next: '下一页' },
        returnToTopLabel: '回到顶部',
        sidebarMenuLabel: '目录',
        langMenuLabel: '切换语言',
        darkModeSwitchLabel: '外观',
        lightModeSwitchTitle: '切换至浅色主题',
        darkModeSwitchTitle: '切换至深色主题',
      },
    },
    en: {
      label: 'English', lang: 'en-US',
      description: 'Local developer tools, database management and API testing in one desktop workbench.',
      themeConfig: {
        nav: [
          { text: 'Features', link: '/en/#workspaces' },
          { text: 'Docs', link: '/en/docs/' },
          { text: 'FAQ', link: '/en/#faq' },
        ],
        sidebar: {
          '/en/docs/': [
            { text: 'Getting started', link: '/en/docs/' },
            { text: 'Data and privacy', link: '/en/docs/storage' },
            { text: 'Full guide in Chinese', link: '/docs/' },
          ],
        },
      },
    },
  },
  themeConfig: {
    logo: '/media/devkit.png',
    i18nRouting: false,
    socialLinks: [{ icon: 'github', link: repo }],
    search: {
      provider: 'local',
      options: {
        locales: {
          root: { translations: {
            button: { buttonText: '搜索文档', buttonAriaLabel: '搜索文档' },
            modal: {
              displayDetails: '显示详情', resetButtonTitle: '清空搜索', backButtonTitle: '关闭搜索',
              noResultsText: '未找到结果', footer: { selectText: '选择', navigateText: '切换', closeText: '关闭' },
            },
          } },
        },
        miniSearch: {
          options: {
            tokenize: (text: string) => Array.from(new Intl.Segmenter('zh', { granularity: 'word' }).segment(text))
              .filter(part => part.isWordLike).map(part => part.segment),
          },
          searchOptions: { combineWith: 'AND', fuzzy: false, prefix: true },
        },
      },
    },
  },
})
