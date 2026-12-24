/**
 * Static allowlist mapping stable kebab-case icon keys to local `@/components/icons/muse`
 * components. Zero dynamic imports, zero external URLs, zero brand icon recoloring.
 */
import { createElement, type ComponentType } from 'react'
import {
  ArchiveIcon,
  ArrowDownIcon,
  ArrowRightIcon,
  ArrowUpIcon,
  BankIcon,
  BookOpenIcon,
  BuildingsIcon,
  CalendarIcon,
  ChartBarIcon,
  ChartLineUpIcon,
  ChartPieSliceIcon,
  CheckCircleIcon,
  CircleIcon,
  ClockIcon,
  CloudIcon,
  CodeIcon,
  CoinsIcon,
  CompassIcon,
  CpuIcon,
  CreditCardIcon,
  CubeIcon,
  CurrencyDollarIcon,
  DatabaseIcon,
  FileTextIcon,
  FireIcon,
  FlagIcon,
  FolderIcon,
  GaugeIcon,
  GearSixIcon,
  GitBranchIcon,
  GlobeIcon,
  HourglassIcon,
  InfoIcon,
  CanvasIcon,
  LightbulbIcon,
  LightningIcon,
  LinkIcon,
  ListBulletsIcon,
  LockIcon,
  MapPinIcon,
  MegaphoneIcon,
  NotebookIcon,
  PenNibIcon,
  PlugIcon,
  PulseIcon,
  ReceiptIcon,
  RocketLaunchIcon,
  ShieldCheckIcon,
  ShoppingCartIcon,
  SparkleIcon,
  SquaresFourIcon,
  StackIcon,
  StarIcon,
  TagIcon,
  TargetIcon,
  TerminalIcon,
  TimerIcon,
  TrendDownIcon,
  TrendUpIcon,
  UserIcon,
  UsersIcon,
  WalletIcon,
  WarningCircleIcon,
  WarningIcon,
  WrenchIcon,
} from '@/components/icons/muse'
import type { ArtifactType } from '@/lib/contract'

export type MuseGlyph = ComponentType<{
  className?: string
  weight?: 'thin' | 'light' | 'regular' | 'bold' | 'fill' | 'duotone'
  'aria-hidden'?: boolean | 'true' | 'false'
}>

export function ArtifactTypeGlyph({
  type,
  className,
}: {
  type: ArtifactType | null | undefined
  className?: string
}) {
  const Icon =
    type === 'webapp'
      ? GlobeIcon
      : type === 'markdown'
      ? FileTextIcon
      : type === 'code' || type === 'html'
        ? CodeIcon
        : type === 'svg'
          ? PenNibIcon
          : type === 'chart'
            ? ChartBarIcon
            : type === 'composition'
              ? CanvasIcon
              : SquaresFourIcon
  return createElement(Icon, { className, 'aria-hidden': true })
}

export const ARTIFACT_ICON_MAP: Record<string, MuseGlyph> = {
  // Trends
  'trend-up': TrendUpIcon,
  'trend-down': TrendDownIcon,
  'chart-line': ChartLineUpIcon,
  'chart-bar': ChartBarIcon,
  'chart-pie': ChartPieSliceIcon,
  activity: PulseIcon,
  gauge: GaugeIcon,
  target: TargetIcon,
  // Finance
  wallet: WalletIcon,
  receipt: ReceiptIcon,
  currency: CurrencyDollarIcon,
  coins: CoinsIcon,
  bank: BankIcon,
  'credit-card': CreditCardIcon,
  'shopping-cart': ShoppingCartIcon,
  tag: TagIcon,
  // Time
  calendar: CalendarIcon,
  clock: ClockIcon,
  timer: TimerIcon,
  hourglass: HourglassIcon,
  flag: FlagIcon,
  rocket: RocketLaunchIcon,
  // Files
  'file-text': FileTextIcon,
  folder: FolderIcon,
  notebook: NotebookIcon,
  book: BookOpenIcon,
  code: CodeIcon,
  database: DatabaseIcon,
  archive: ArchiveIcon,
  layers: StackIcon,
  // Users
  user: UserIcon,
  users: UsersIcon,
  building: BuildingsIcon,
  globe: GlobeIcon,
  megaphone: MegaphoneIcon,
  sparkle: SparkleIcon,
  // Status
  'check-circle': CheckCircleIcon,
  warning: WarningIcon,
  error: WarningCircleIcon,
  info: InfoIcon,
  shield: ShieldCheckIcon,
  lock: LockIcon,
  lightbulb: LightbulbIcon,
  star: StarIcon,
  fire: FireIcon,
  bolt: LightningIcon,
  // Navigation
  'arrow-right': ArrowRightIcon,
  'arrow-up': ArrowUpIcon,
  'arrow-down': ArrowDownIcon,
  compass: CompassIcon,
  'map-pin': MapPinIcon,
  link: LinkIcon,
  list: ListBulletsIcon,
  // Tech
  cpu: CpuIcon,
  terminal: TerminalIcon,
  'git-branch': GitBranchIcon,
  wrench: WrenchIcon,
  gear: GearSixIcon,
  cloud: CloudIcon,
  plug: PlugIcon,
  cube: CubeIcon,
}

export function resolveArtifactIcon(name: string | undefined): MuseGlyph {
  if (!name) return CircleIcon
  return ARTIFACT_ICON_MAP[name] ?? CircleIcon
}
