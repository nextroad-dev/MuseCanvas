import {
  BookOpenIcon,
  BriefcaseIcon,
  ChartBarIcon,
  CodeIcon,
  FlaskIcon,
  FolderSimpleIcon,
  GlobeIcon,
  PaletteIcon,
  PenNibIcon,
  SparkleIcon,
} from '@/components/icons/muse'

export type ProjectIconId =
  | 'folder'
  | 'pen'
  | 'code'
  | 'flask'
  | 'palette'
  | 'book'
  | 'briefcase'
  | 'sparkles'
  | 'chart'
  | 'globe'

export interface ProjectIconOption {
  id: ProjectIconId
  label: string
}

export const PROJECT_ICON_OPTIONS: readonly ProjectIconOption[] = [
  { id: 'folder', label: '文件夹' },
  { id: 'pen', label: '写作' },
  { id: 'code', label: '开发' },
  { id: 'flask', label: '研究' },
  { id: 'palette', label: '设计' },
  { id: 'book', label: '阅读' },
  { id: 'briefcase', label: '工作' },
  { id: 'sparkles', label: '创意' },
  { id: 'chart', label: '数据' },
  { id: 'globe', label: '探索' },
]

export function ProjectIcon({ name, className }: { name?: string | null; className?: string }) {
  switch (name) {
    case 'pen':
      return <PenNibIcon className={className} aria-hidden="true" />
    case 'code':
      return <CodeIcon className={className} aria-hidden="true" />
    case 'flask':
      return <FlaskIcon className={className} aria-hidden="true" />
    case 'palette':
      return <PaletteIcon className={className} aria-hidden="true" />
    case 'book':
      return <BookOpenIcon className={className} aria-hidden="true" />
    case 'briefcase':
      return <BriefcaseIcon className={className} aria-hidden="true" />
    case 'sparkles':
      return <SparkleIcon className={className} aria-hidden="true" />
    case 'chart':
      return <ChartBarIcon className={className} aria-hidden="true" />
    case 'globe':
      return <GlobeIcon className={className} aria-hidden="true" />
    default:
      return <FolderSimpleIcon className={className} aria-hidden="true" />
  }
}

export interface ProjectTemplate {
  id: string
  label: string
  icon: ProjectIconId
  suggestedName: string
  description: string
  instructions: string
}

export const PROJECT_TEMPLATES: readonly ProjectTemplate[] = [
  {
    id: 'blank',
    label: '空白项目',
    icon: 'folder',
    suggestedName: '',
    description: '',
    instructions: '',
  },
  {
    id: 'writing',
    label: '内容写作',
    icon: 'pen',
    suggestedName: '内容写作',
    description: '用于长文草拟、大纲推演、润色与结构审校。',
    instructions:
      '请协助我进行结构化写作：优先给出清晰大纲与论点层次，保持自然克制的中文表达，修改文本时说明改动要点。',
  },
  {
    id: 'coding',
    label: '代码研发',
    icon: 'code',
    suggestedName: '代码研发',
    description: '用于架构设计、代码评审、排错与文档维护。',
    instructions:
      '回答技术问题时先给结论与边界条件，代码优先简洁可维护且类型安全，避免无根据的假设。',
  },
  {
    id: 'research',
    label: '专题研究',
    icon: 'flask',
    suggestedName: '专题研究',
    description: '用于资料整理、多源对比分析与研究报告产出。',
    instructions:
      '请基于已附资料与检索结果进行客观分析，明确区分事实依据与推论，结论尽量以结构化表格或报告呈现。',
  },
  {
    id: 'design',
    label: '设计策划',
    icon: 'palette',
    suggestedName: '设计策划',
    description: '用于产品方案、信息架构、交互走查与视觉探索。',
    instructions:
      '从用户任务路径与信息层级出发给出具体可执行的设计建议，必要时用清晰的页面结构或可视化稿件呈现。',
  },
]
