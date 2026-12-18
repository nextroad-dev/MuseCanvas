import type { Conversation } from '@/types'

/** Placeholder data for the M0 layout shell; replaced by SQLite in M1. */
export const demoConversations: Conversation[] = [
  {
    id: 'c-welcome',
    title: '欢迎使用 MuseCanvas',
    messages: [
      { id: 'm1', role: 'user', content: '你好,你能做什么?' },
      {
        id: 'm2',
        role: 'assistant',
        content:
          '我是 MuseCanvas 的创作 Agent。需要写文档、代码、网页、SVG 或图表时,我会把成果做成 Artifact,显示在右侧面板里,你可以预览、编辑和回滚版本。',
      },
    ],
    artifacts: [],
  },
  {
    id: 'c-landing',
    title: '产品落地页草稿',
    messages: [
      { id: 'm1', role: 'user', content: '帮我写一个极简的产品落地页。' },
      {
        id: 'm2',
        role: 'assistant',
        content: '已生成落地页和一份配套的文案说明。',
        artifactIds: ['a-html', 'a-md'],
      },
    ],
    artifacts: [
      {
        id: 'a-html',
        type: 'html',
        title: 'landing.html',
        content: `<!doctype html><html><body style="font-family:system-ui;margin:0;display:grid;place-items:center;height:100vh;background:#f7f7f3;color:#1a1a18"><main style="text-align:center"><h1 style="font-weight:400;font-size:48px;margin:0">MuseCanvas</h1><p style="color:#666660">本地优先的创作 Agent</p></main></body></html>`,
      },
      {
        id: 'a-md',
        type: 'markdown',
        title: '文案说明.md',
        content: '# 落地页文案\n\n- 主标题:MuseCanvas\n- 副标题:本地优先的创作 Agent\n',
      },
    ],
  },
]
