import type { SVGProps } from 'react'
import './muse.css'

type Props = SVGProps<SVGSVGElement> & {
  size?: number | string
  weight?: 'thin' | 'light' | 'regular' | 'bold' | 'fill' | 'duotone'
  motion?: 'static' | 'auto'
}
const widths = { thin: 1, light: 1.35, regular: 1.55, bold: 2, fill: 1.8, duotone: 1.55 }

type Part = readonly [path: string, action?: Action]
type Action =
  | 'facet'
  | 'blink'
  | 'smile'
  | 'trace'
  | 'write'
  | 'pen'
  | 'wave'
  | 'meridian'
  | 'latitude'
  | 'dialA'
  | 'dialB'
  | 'scan'
  | 'lid'
  | 'collapse'
  | 'duplicate'
  | 'thread'
  | 'receive'
  | 'partition'
  | 'tile'
  | 'openLeft'
  | 'openRight'
  | 'layerTop'
  | 'layerBase'
  | 'bloom'
  | 'twinkle'
  | 'round'
  | 'dot'
  | 'flap'
  | 'launch'
  | 'foldX'
  | 'foldY'
  | 'sweep'
  | 'tick'
  | 'unfold'
  | 'bar'
  | 'alert'
  | 'hand'
  | 'hour'
  | 'rewind'
  | 'needle'
  | 'sand'
  | 'page'
  | 'sector'
  | 'cursor'
  | 'coin'
  | 'compass'
  | 'flame'
  | 'flag'
  | 'liquid'
  | 'bubble'
  | 'sunrise'
  | 'unlock'
  | 'ping'
  | 'sound'
  | 'eclipse'
  | 'exit'
  | 'rays'
  | 'latch'
  | 'jaw'
  | 'scope'

const frame = 'M5 4H19q2 0 2 2V18q0 2-2 2H5q-2 0-2-2V6q0-2 2-2Z'
const ring = 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0Z'
const sheet = 'M6 3h9l5 5v11q0 2-2 2H6q-2 0-2-2V5q0-2 2-2ZM15 3v5h5'
const shield = 'M12 2.5l8 3V14l-8 7.5L4 14V5.5Z'

// Only individual parts move. A leading ! marks a filled silhouette.
function glyph(name: string, ...parts: Part[]) {
  return function MuseIcon({ size = '1em', weight = 'regular', motion = 'auto', ...props }: Props) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24"
        fill="none" stroke="currentColor" strokeWidth={widths[weight]}
        strokeLinecap="round" strokeLinejoin="round"
        data-muse={motion === 'static' ? 'static' : name}
        aria-hidden={props['aria-label'] || props['aria-labelledby'] ? undefined : true}
        {...props}>
        {parts.map(([path, action], index) => {
          const solid = path.startsWith('!')
          const tint = index === 0 && (weight === 'fill' || weight === 'duotone')
          return (
            <path key={index} data-part={action} pathLength={1}
              d={solid ? path.slice(1) : path}
              stroke={solid ? 'none' : undefined}
              fill={solid || tint ? 'currentColor' : undefined}
              fillOpacity={solid || !tint ? undefined : weight === 'fill' ? 0.32 : 0.16}
            />
          )
        })}
      </svg>
    )
  }
}

export const ArchiveIcon = glyph('Archive',
  ['M4 9v9q0 2 2 2h12q2 0 2-2V9'],
  ['M3 8V5q0-1 1-1h16q1 0 1 1v3Z', 'lid'],
  ['M10 12h4', 'write'],
)
export const ArchiveBoxIcon = glyph('ArchiveBox',
  ['M3 9v8q0 3 3 3h12q3 0 3-3V9Z'],
  ['M3 9l3-5h12l3 5', 'flap'],
  ['M9.5 13h5', 'write'],
)
export const ArrowClockwiseIcon = glyph('ArrowClockwise',
  ['M20.5 14A8.6 8.6 0 1 1 20 9', 'sweep'],
  ['M20.5 3.5V10H14', 'foldY'],
)
export const ArrowCounterClockwiseIcon = glyph('ArrowCounterClockwise',
  ['M3.5 14A8.6 8.6 0 1 0 4 9', 'sweep'],
  ['M3.5 3.5V10H10', 'foldY'],
)
export const ArrowDownIcon = glyph('ArrowDown',
  ['M12 4v16', 'receive'],
  ['M4.8 13 12 20l7.2-7', 'foldX'],
)
export const ArrowLeftIcon = glyph('ArrowLeft',
  ['M20 12H4', 'write'],
  ['M11 5l-7 7 7 7', 'foldY'],
)
export const ArrowRightIcon = glyph('ArrowRight',
  ['M4 12h16', 'write'],
  ['M13 5l7 7-7 7', 'foldY'],
)
export const ArrowSquareOutIcon = glyph('ArrowSquareOut',
  ['M10 4H5q-2 0-2 2v13q0 2 2 2h13q2 0 2-2v-5'],
  ['M10 14 21 3M14 3h7v7', 'trace'],
)
export const ArrowUUpLeftIcon = glyph('ArrowUUpLeft',
  ['M21 18q0-8.5-8-8.5H3', 'trace'],
  ['M9 3.5l-6 6 6 6', 'foldY'],
)
export const ArrowUpIcon = glyph('ArrowUp',
  ['M12 20V4', 'launch'],
  ['M5 11l7-7 7 7', 'foldX'],
)
export const ArrowsClockwiseIcon = glyph('ArrowsClockwise',
  ['M3 10q4-11 15-4l2.5 2V3M20.5 8h-5', 'sweep'],
  ['M21 14q-4 11-15 4l-2.5-2v5M3.5 16h5', 'sweep'],
)
export const ArrowsDownUpIcon = glyph('ArrowsDownUp',
  ['M7 4v16m-4.5-4.5L7 20l4.5-4.5', 'receive'],
  ['M17 20V4m-4.5 4.5L17 4l4.5 4.5', 'launch'],
)
export const ArrowsInSimpleIcon = glyph('ArrowsInSimple',
  ['M3.5 3.5 10 10M3 10h7V3', 'trace'],
  ['M20.5 20.5 14 14m7 0h-7v7', 'trace'],
)
export const ArrowsLeftRightIcon = glyph('ArrowsLeftRight',
  ['M3 8h18l-5-5', 'write'],
  ['M21 16H3l5 5', 'write'],
)
export const ArrowsOutSimpleIcon = glyph('ArrowsOutSimple',
  ['M10 10 3.5 3.5M3.5 10V3.5H10', 'trace'],
  ['M14 14l6.5 6.5M14 20.5h6.5V14', 'trace'],
)
export const AudioWaveformIcon = glyph('AudioWaveform',
  ['M4 10v4', 'wave'],
  ['M8 6v12', 'wave'],
  ['M12 3v18', 'wave'],
  ['M16 6v12', 'wave'],
  ['M20 10v4', 'wave'],
)
export const BankIcon = glyph('Bank',
  ['M3 8l8-5q1-.6 2 0l8 5ZM3 21h18'],
  ['M6 17.5V11', 'bar'],
  ['M12 17.5V11', 'bar'],
  ['M18 17.5V11', 'bar'],
)
export const BookOpenIcon = glyph('BookOpen',
  ['M12 6 3 4v14l9 2 9-2V4l-9 2v14'],
  ['M21 4l-9 4v12l9-4', 'page'],
)
export const BookmarkSimpleIcon = glyph('BookmarkSimple',
  ['M5.5 20V5q0-2 2-2h9q2 0 2 2v15'],
  ['M18.5 20l-6.5-4.2L5.5 20', 'trace'],
)
export const BrainIcon = glyph('Brain',
  ['M12 5Q9 0 5.5 5L5 7c-4 2-4 8 0 10 1 5 5 5 7 2 2 3 6 3 7-2 4-2 4-8 0-10l-.5-2Q15 0 12 5v14'],
  ['M5 7q4 0 4 4M5 17q0-3 3-3', 'trace'],
  ['M19 17q-4 0-4-4m4-6q0 3-3 3', 'trace'],
)
export const BriefcaseIcon = glyph('Briefcase',
  ['M5 7H19q2 0 2 2V18q0 2-2 2H5q-2 0-2-2V9q0-2 2-2ZM8 7V3h8v4'],
  ['M3 11l9 3 9-3M12 13v3', 'flap'],
)
export const BuildingsIcon = glyph('Buildings',
  ['M2.5 21H22M4 21V5q0-2 2-2h6q2 0 2 2v16m0-12h4q2 0 2 2v10'],
  ['M8 7h2', 'write'],
  ['M8 11h2', 'write'],
  ['M8 15h2', 'write'],
)
export const CalendarIcon = glyph('Calendar',
  [frame],
  ['M3 9h18M7 2v4m10-4v4', 'flap'],
  ['M9 14l2 2 4-4', 'tick'],
)
export const CanvasIcon = glyph('Canvas',
  ['M3 9V3h6m6 0h6v6m0 6v6h-6m-6 0H3v-6'],
  ['M6 15l4-7 4 8 4-7', 'trace'],
)
export const CaretDownIcon = glyph('CaretDown',
  ['M6 9l6 6 6-6', 'foldX'],
)
export const CaretRightIcon = glyph('CaretRight',
  ['M9 6l6 6-6 6', 'foldY'],
)
export const ChartBarIcon = glyph('ChartBar',
  ['M3 21h18'],
  ['M5 17V9', 'bar'],
  ['M12 17V3', 'bar'],
  ['M19 17v-5', 'bar'],
)
export const ChartLineUpIcon = glyph('ChartLineUp',
  ['M3 3v15q0 3 3 3h15'],
  ['M6.5 15l4.8-5 3.5 3L21 5m-5 0h5v5', 'trace'],
)
export const ChartPieSliceIcon = glyph('ChartPieSlice',
  ['M10.5 3a9 9 0 1 0 10.5 10.5H10.5Z'],
  ['M14 2.5V10h7.5A9 9 0 0 0 14 2.5Z', 'sector'],
)
export const ChatCircleIcon = glyph('ChatCircle',
  ['M12 3a9 9 0 1 1-4.5 16.8L3 21l1.2-4.5A9 9 0 0 1 12 3Z'],
  ['M8.5 13.5l2 1.5h3l2-1.5', 'smile'],
)
export const ChatTextIcon = glyph('ChatText',
  ['M6 4h12q3 0 3 3v8q0 3-3 3h-7l-5 4v-4q-3 0-3-3V7q0-3 3-3Z'],
  ['M7.5 9H16.5', 'write'],
  ['M7.5 13h6', 'write'],
)
export const CheckIcon = glyph('Check',
  ['M4 12l5.5 5.5L20 7', 'tick'],
)
export const CheckCircleIcon = glyph('CheckCircle',
  [ring],
  ['M7.5 12l3.1 3.1L17 8.8', 'tick'],
)
export const CircleIcon = glyph('Circle',
  [ring, 'sweep'],
)
export const CircleNotchIcon = glyph('CircleNotch',
  ['M21 10a9.2 9.2 0 1 1-8-7.2', 'sweep'],
)
export const ClockIcon = glyph('Clock',
  [ring],
  ['M12 12V6.4', 'hand'],
  ['M12 12l4 2.5', 'hour'],
)
export const ClockCounterClockwiseIcon = glyph('ClockCounterClockwise',
  ['M3.2 10A9 9 0 1 1 4 17M3 4.7V10h5.3'],
  ['M12 12V7', 'rewind'],
  ['M12 12l3.5 2.2', 'hour'],
)
export const CloudIcon = glyph('Cloud',
  ['M7 18.5a4.8 4.8 0 0 1-.8-9.5 6.8 6.8 0 0 1 13 1.3 4.3 4.3 0 0 1-1.6 8.2Z', 'trace'],
)
export const CloudArrowDownIcon = glyph('CloudArrowDown',
  ['M6 17a4.6 4.6 0 0 1 .1-9 6.8 6.8 0 0 1 13 1.3 4.1 4.1 0 0 1-1 7.7'],
  ['M12 11v10m-3.5-3.5L12 21l3.5-3.5', 'receive'],
)
export const CodeIcon = glyph('Code',
  ['M7.5 7 2.8 12l4.7 5', 'openLeft'],
  ['M14 4.5l-4 15', 'trace'],
  ['M16.5 7l4.7 5-4.7 5', 'openRight'],
)
export const CoinsIcon = glyph('Coins',
  ['M9 18a6.6 6.6 0 1 0 9-9'],
  ['M15 9A6.2 6.2 0 1 1 2.6 9 6.2 6.2 0 1 1 15 9ZM8.8 7v4', 'coin'],
)
export const ColumnsIcon = glyph('Columns',
  [frame],
  ['M12 4v16', 'partition'],
)
export const CompassIcon = glyph('Compass',
  [ring],
  ['M16.6 7.4l-3 6.2-6.2 3 3-6.2ZM12 12h.01', 'compass'],
)
export const CopyIcon = glyph('Copy',
  ['M10 8H19q2 0 2 2V19q0 2-2 2H10q-2 0-2-2V10q0-2 2-2Z'],
  ['M5 16q-2 0-2-2V5q0-2 2-2h9q2 0 2 2', 'duplicate'],
)
export const CopySimpleIcon = glyph('CopySimple',
  ['M8.5 7H19.5q1.5 0 1.5 1.5V19.5q0 1.5-1.5 1.5H8.5q-1.5 0-1.5-1.5V8.5q0-1.5 1.5-1.5Z'],
  ['M3 15V4.5Q3 3 4.5 3H15', 'duplicate'],
)
export const CornersOutIcon = glyph('CornersOut',
  ['M3 9V3h6', 'trace'],
  ['M15 3h6v6', 'trace'],
  ['M21 15v6h-6', 'trace'],
  ['M9 21H3v-6', 'trace'],
)
export const CpuIcon = glyph('Cpu',
  ['M8 5h8q3 0 3 3v8q0 3-3 3H8q-3 0-3-3V8q0-3 3-3ZM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3'],
  ['M9 9h6v6H9Z', 'tile'],
)
export const CreditCardIcon = glyph('CreditCard',
  [frame],
  ['M3 9h18', 'write'],
  ['M7 15h4', 'scan'],
)
export const CubeIcon = glyph('Cube',
  ['M12 2 21 7v10l-9 5-9-5V7Z'],
  ['M3 7 12 12l9-5M12 12v10', 'facet'],
  ['M7.5 4.5l9 5V14', 'trace'],
)
export const CurrencyDollarIcon = glyph('CurrencyDollar',
  ['M12 2.5v19'],
  ['M17 6q-2-1.5-5-1.5c-6.8 0-6.8 6.7 0 7.5s6.8 7.5 0 7.5q-4 0-6-2', 'trace'],
)
export const DatabaseIcon = glyph('Database',
  ['M4 6v12a8 3.2 0 0 0 16 0V6'],
  ['M4 6a8 3.2 0 1 0 16 0 8 3.2 0 1 0-16 0', 'layerTop'],
  ['M4 12a8 3 0 0 0 16 0', 'trace'],
)
export const DetectiveIcon = glyph('Detective',
  ['M2 10.5h20M5 10l3-7 4 2 4-2 3 7M10 16h4'],
  ['M10 16a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 1 1 6.6 0M20.6 16a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 1 1 6.6 0', 'blink'],
)
export const DotsThreeIcon = glyph('DotsThree',
  ['!M4.2 10.5H5.8q0.7 0 0.7 0.7V12.8q0 0.7-0.7 0.7H4.2q-0.7 0-0.7-0.7V11.2q0-0.7 0.7-0.7Z', 'dot'],
  ['!M11.2 10.5H12.8q0.7 0 0.7 0.7V12.8q0 0.7-0.7 0.7H11.2q-0.7 0-0.7-0.7V11.2q0-0.7 0.7-0.7Z', 'dot'],
  ['!M18.2 10.5H19.8q0.7 0 0.7 0.7V12.8q0 0.7-0.7 0.7H18.2q-0.7 0-0.7-0.7V11.2q0-0.7 0.7-0.7Z', 'dot'],
)
export const DownloadSimpleIcon = glyph('DownloadSimple',
  ['M3 16v3q0 1.5 1.5 1.5h15Q21 20.5 21 19v-3'],
  ['M12 3v12m-5-5 5 5 5-5', 'receive'],
)
export const EyeIcon = glyph('Eye',
  ['M2 12l5-5.5h10l5 5.5-5 5.5H7Z', 'blink'],
  ['M15.2 12a3.2 3.2 0 1 1-6.4 0 3.2 3.2 0 1 1 6.4 0', 'blink'],
)
export const FileCodeIcon = glyph('FileCode',
  [sheet],
  ['M10.5 10 8 13l2.5 3', 'openLeft'],
  ['M14 10l2.5 3-2.5 3', 'openRight'],
)
export const FileCsvIcon = glyph('FileCsv',
  [sheet],
  ['M8.5 16v-4', 'bar'],
  ['M12 16V9', 'bar'],
  ['M15.5 16v-2', 'bar'],
)
export const FileDocIcon = glyph('FileDoc',
  [sheet],
  ['M8.5 10h7', 'write'],
  ['M8.5 13h7', 'write'],
  ['M8.5 16h4', 'write'],
)
export const FileHtmlIcon = glyph('FileHtml',
  [sheet],
  ['M8 10v6m8-6v6', 'trace'],
  ['M8 13h8', 'write'],
)
export const FilePdfIcon = glyph('FilePdf',
  [sheet],
  ['M10 17V9h3a2.5 2.5 0 0 1 0 5h-3', 'trace'],
)
export const FilePlusIcon = glyph('FilePlus',
  [sheet],
  ['M8.5 13h7', 'write'],
  ['M12 9.5v7', 'unfold'],
)
export const FileSvgIcon = glyph('FileSvg',
  [sheet],
  ['M8 16q4-14 8 0', 'trace'],
  ['M12 9v.4', 'dot'],
)
export const FileTextIcon = glyph('FileText',
  [sheet],
  ['M8 11h8', 'write'],
  ['M8 15h5', 'write'],
)
export const FileXlsIcon = glyph('FileXls',
  [sheet],
  ['M9 10l6 6', 'trace'],
  ['M15 10l-6 6', 'trace'],
)
export const FireIcon = glyph('Fire',
  ['M11 2C12 7 4.5 9 4.5 14a7.5 7.5 0 0 0 15 0q0-4-3-7l-1.8 3Q15 5 11 2Z'],
  ['M9 20q-1-4 3-7 4 3 3 7', 'flame'],
)
export const FlagIcon = glyph('Flag',
  ['M5 3v18'],
  ['M5 5c5-5 10 4 15-1v10c-5 5-10-4-15 1', 'flag'],
)
export const FlaskIcon = glyph('Flask',
  ['M8 3h8m-6 0v7L4.5 18q-1.5 3 2 3h11q3.5 0 2-3L14 10V3'],
  ['M7.2 14q3-1 5 0t4.6 0', 'liquid'],
  ['M12 17v.2', 'bubble'],
)
export const FloppyDiskIcon = glyph('FloppyDisk',
  ['M6 3h10l5 5v10q0 3-3 3H6q-3 0-3-3V6q0-3 3-3ZM8 3v6h8V3'],
  ['M7 21v-6q0-2 2-2h6q2 0 2 2v6', 'bar'],
)
export const FolderIcon = glyph('Folder',
  ['M3 17V5.5Q3 4 4.5 4H9l3 3h7.5Q21 7 21 8.5V10'],
  ['M3 10h18l-1 8.5q-.2 1.5-2 1.5H5q-2 0-2-2Z', 'flap'],
)
export const FolderOpenIcon = glyph('FolderOpen',
  ['M3 18V6q0-2 2-2h4l3 3h7'],
  ['M3 20l3-10h16l-3 10Z', 'flap'],
)
export const FolderSimpleIcon = glyph('FolderSimple',
  ['M3 6q0-2 2-2h4l3 3h7q2 0 2 2v9q0 2-2 2H5q-2 0-2-2Z'],
  ['M3 10h9', 'write'],
)
export const GaugeIcon = glyph('Gauge',
  ['M4 18.5a9.5 9.5 0 1 1 16 0ZM6.5 12H7m5-5v1'],
  ['M12 15l5-5', 'needle'],
)
export const GearSixIcon = glyph('GearSix',
  ['M3 7h3m5 0h10M3 17h10m5 0h3'],
  ['M7.2 4.5H9.8q1.2 0 1.2 1.2V8.3q0 1.2-1.2 1.2H7.2q-1.2 0-1.2-1.2V5.7q0-1.2 1.2-1.2Z', 'dialA'],
  ['M14.2 14.5H16.8q1.2 0 1.2 1.2V18.3q0 1.2-1.2 1.2H14.2q-1.2 0-1.2-1.2V15.7q0-1.2 1.2-1.2Z', 'dialB'],
)
export const GitBranchIcon = glyph('GitBranch',
  ['M8 5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0M8 19a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0M21 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0'],
  ['M5.5 8v8', 'trace'],
  ['M5.5 16q13 0 13-7.5', 'trace'],
)
export const GlobeIcon = glyph('Globe',
  [ring],
  ['M12 3Q4 12 12 21 20 12 12 3Z', 'meridian'],
  ['M3 11.5Q12 13.5 21 11.5', 'latitude'],
)
export const HourglassIcon = glyph('Hourglass',
  ['M5 3h14M5 21h14M6.5 3c0 7 5.5 6.5 5.5 9s-5.5 2-5.5 9M17.5 3c0 7-5.5 6.5-5.5 9s5.5 2 5.5 9'],
  ['M10 6h4', 'sand'],
  ['M10 18h4', 'bar'],
)
export const ImageIcon = glyph('Image',
  [frame],
  ['M3 16l4-4 4 3 5-5 5 5', 'trace'],
  ['M10 8.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0', 'sunrise'],
)
export const InfoIcon = glyph('Info',
  [ring],
  ['!M13.2 7.6a1.2 1.2 0 1 1-2.4 0 1.2 1.2 0 1 1 2.4 0', 'dot'],
  ['M10.5 11H12v6h1.5', 'trace'],
)
export const KeyIcon = glyph('Key',
  ['M11 14a6.4 6.4 0 1 0-1-5L3 16v5h4v-3h3v-3Z'],
  ['M18 7.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0', 'coin'],
)
export const LayoutIcon = glyph('Layout',
  [frame],
  ['M10 4v16', 'partition'],
  ['M10 11h11', 'write'],
)
export const LightbulbIcon = glyph('Lightbulb',
  ['M9 17c-.5-3-4-4-4-8a7 7 0 0 1 14 0c0 4-3.5 5-4 8ZM10 21h4'],
  ['M9 9l3 3 3-3m-3 3v4', 'twinkle'],
)
export const LightningIcon = glyph('Lightning',
  ['M14 2 4.5 13H11l-1 9 9.5-11H13Z', 'trace'],
)
export const LinkIcon = glyph('Link',
  ['M10 7l2-2a5 5 0 1 1 7 7l-3 3q-3 3-6 0', 'thread'],
  ['M14 9q-3-3-6 0l-3 3a5 5 0 1 0 7 7l2-2', 'thread'],
)
export const LinkSimpleIcon = glyph('LinkSimple',
  ['M9 7l2-2a5.6 5.6 0 0 1 8 8l-2 2M7 9l-2 2a5.6 5.6 0 0 0 8 8l2-2'],
  ['M8.7 15.3l6.6-6.6', 'trace'],
)
export const ListBulletsIcon = glyph('ListBullets',
  ['M3.5 6.5h.2M3.5 12h.2M3.5 17.5h.2'],
  ['M8 6.5h13', 'write'],
  ['M8 12h10', 'write'],
  ['M8 17.5h12', 'write'],
)
export const LockIcon = glyph('Lock',
  ['M7 10H17q2 0 2 2V19q0 2-2 2H7q-2 0-2-2V12q0-2 2-2ZM12 14v3'],
  ['M8 10V7a4 4 0 0 1 8 0v3', 'unlock'],
)
export const MagnifyingGlassIcon = glyph('MagnifyingGlass',
  ['M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0M16 16l5 5'],
  ['M6.5 10.5a4 4 0 0 1 4-4', 'scan'],
)
export const MapPinIcon = glyph('MapPin',
  ['M12 22 4 12V7l4-4h8l4 4v5Z'],
  ['M14.7 10a2.7 2.7 0 1 1-5.4 0 2.7 2.7 0 1 1 5.4 0', 'ping'],
)
export const MegaphoneIcon = glyph('Megaphone',
  ['M3 9h5l9-5v14l-9-4H3ZM8 9v5m-3 0 2 7h3l-1-6'],
  ['M20 8q2 3 0 6', 'sound'],
)
export const MinusIcon = glyph('Minus',
  ['M4.5 12h15', 'write'],
)
export const MonitorIcon = glyph('Monitor',
  ['M5 3H19q2 0 2 2V15q0 2-2 2H5q-2 0-2-2V5q0-2 2-2ZM12 17v4'],
  ['M8 21h8', 'write'],
  ['M7 7h5', 'scan'],
)
export const MoonIcon = glyph('Moon',
  ['M11 3a9 9 0 1 0 10 10A8.3 8.3 0 0 1 11 3Z', 'eclipse'],
  ['M17 3v6m-3-3h6', 'twinkle'],
)
export const NewChatIcon = glyph('NewChat',
  ['M12 3H6q-3 0-3 3v12q0 3 3 3h12q3 0 3-3v-6'],
  ['M10 14v-3l8-8 3 3-8 8Z', 'pen'],
  ['M8 17h7', 'write'],
)
export const NotebookIcon = glyph('Notebook',
  ['M6 3h11q3 0 3 3v12q0 3-3 3H6ZM3 8h5m-5 4h5m-5 4h5'],
  ['M11 8h5', 'write'],
  ['M11 12h3', 'write'],
)
export const PaletteIcon = glyph('Palette',
  ['M12 21a9 9 0 1 1 9-9q0 3-4 3h-2c-5 0 1 6-3 6Z'],
  ['M7 10v.6', 'dot'],
  ['M11 6.8v.6', 'dot'],
  ['M16 9v.6', 'dot'],
  ['M7 15v.6', 'dot'],
)
export const PaperclipIcon = glyph('Paperclip',
  ['M21 10l-9.4 9.4a5.6 5.6 0 0 1-8-7.9l8-8a4 4 0 0 1 5.7 5.6l-8 8a2.3 2.3 0 0 1-3.2-3.2l7.4-7.4', 'thread'],
)
export const PauseCircleIcon = glyph('PauseCircle',
  [ring],
  ['M9.5 8.8v6.4', 'bar'],
  ['M14.5 8.8v6.4', 'bar'],
)
export const PenNibIcon = glyph('PenNib',
  ['M3 21l4-13 9-3 3 3-3 9ZM15 4l2-2 5 5-2 2'],
  ['M3 21l7-7a2.1 2.1 0 1 1 3-3 2.1 2.1 0 1 1-3 3', 'trace'],
)
export const PencilSimpleIcon = glyph('PencilSimple',
  ['M3.5 15.5 16 3l5 5L8.5 20.5h-5ZM13 6l5 5', 'pen'],
  ['M13 20.5h8', 'write'],
)
export const PlugIcon = glyph('Plug',
  ['M6 8h12v3a6 6 0 0 1-12 0ZM12 17v5'],
  ['M9 3v5m6-5v5', 'unfold'],
)
export const PlusIcon = glyph('Plus',
  ['M3.8 12h16.4', 'write'],
  ['M12 3.8v16.4', 'unfold'],
)
export const ProhibitIcon = glyph('Prohibit',
  [ring],
  ['M5.6 5.6l12.8 12.8', 'trace'],
)
export const PulseIcon = glyph('Pulse',
  ['M2 12h4.5L10 4l4 16 3.5-8H22', 'trace'],
)
export const ReceiptIcon = glyph('Receipt',
  ['M5 21V5q0-2 2-2h10q2 0 2 2v16l-4-2.5-3 2.5-3-2.5Z'],
  ['M9 8h6', 'write'],
  ['M9 12h4', 'write'],
)
export const RobotIcon = glyph('Robot',
  ['M5.5 7H18.5q2.5 0 2.5 2.5V16.5q0 2.5-2.5 2.5H5.5q-2.5 0-2.5-2.5V9.5q0-2.5 2.5-2.5ZM12 7V3m-2 0h4'],
  ['M8.5 11v4M15.5 11v4', 'blink'],
)
export const RocketLaunchIcon = glyph('RocketLaunch',
  ['M7 13Q10 3 21 3q0 11-10 14ZM9 9H5l-3 5 5-1m8 2v4l-5 3 1-5M16 8l-1 1'],
  ['M7 17l-4 4M5 16l-2 2m5 1-2 2', 'flame'],
)
export const ShieldCheckIcon = glyph('ShieldCheck',
  [shield],
  ['M8 12l3 3 5-5.5', 'tick'],
)
export const ShieldSlashIcon = glyph('ShieldSlash',
  ['M4 5v9l8 7.5 4-4M9 3.5l3-1 8 3V14'],
  ['M3 3l18 18', 'trace'],
)
export const ShoppingCartIcon = glyph('ShoppingCart',
  ['M2 4h3l3 12h10q2 0 2.4-2L22 7H6'],
  ['M9 20h.7', 'dot'],
  ['M18 20h.7', 'dot'],
)
export const SidebarSimpleIcon = glyph('SidebarSimple',
  [frame],
  ['M9 4v16M5.6 8h.4', 'partition'],
)
export const SignOutIcon = glyph('SignOut',
  ['M11 3H7q-3 0-3 3v12q0 3 3 3h4'],
  ['M10 12h12m-5-5 5 5-5 5', 'exit'],
)
export const SlidersHorizontalIcon = glyph('SlidersHorizontal',
  ['M3 5h18M3 12h18M3 19h18'],
  ['M7 3v4M7 17v4', 'dialA'],
  ['M17 10v4', 'dialB'],
)
export const SparkleIcon = glyph('Sparkle',
  ['!M10 4l2.8 6.2L19 13l-6.2 2.8L10 22l-2.8-6.2L1 13l6.2-2.8Z', 'bloom'],
  ['!M18.5 1l1.4 3.1L23 5.5l-3.1 1.4L18.5 10l-1.4-3.1L14 5.5l3.1-1.4Z', 'twinkle'],
)
export const SquareIcon = glyph('Square',
  ['M5.5 3.5H18.5q2 0 2 2V18.5q0 2-2 2H5.5q-2 0-2-2V5.5q0-2 2-2Z', 'trace'],
)
export const SquaresFourIcon = glyph('SquaresFour',
  ['M4 3H9q1 0 1 1V9q0 1-1 1H4q-1 0-1-1V4q0-1 1-1ZM4 14H9q1 0 1 1V20q0 1-1 1H4q-1 0-1-1V15q0-1 1-1ZM15 14H20q1 0 1 1V20q0 1-1 1H15q-1 0-1-1V15q0-1 1-1Z'],
  ['M17.5 2.5l4 4-4 4-4-4Z', 'tile'],
)
export const StackIcon = glyph('Stack',
  ['M4 7l8-4 8 4-8 4Z', 'layerTop'],
  ['M3 12l9 4 9-4'],
  ['M3 17l9 4 9-4', 'layerBase'],
)
export const StarIcon = glyph('Star',
  ['M12 2.5l3 6 6.5.8-4.7 4.9 1 6.6-5.8-3-5.8 3 1-6.6-4.7-4.9L9 8.5Z', 'trace'],
)
export const StopIcon = glyph('Stop',
  ['!M7 5H17q2 0 2 2V17q0 2-2 2H7q-2 0-2-2V7q0-2 2-2Z', 'round'],
)
export const SunIcon = glyph('Sun',
  ['M16.3 12a4.3 4.3 0 1 1-8.6 0 4.3 4.3 0 1 1 8.6 0'],
  ['M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2 1.4 1.4M5 19l1.4-1.4M17.6 6.4 19 5', 'rays'],
)
export const SwapIcon = glyph('Swap',
  ['M3 8h14l-4-4m4 4-3.5 3.5', 'write'],
  ['M21 16H7l4 4m-4-4 3.5-3.5', 'write'],
)
export const TableIcon = glyph('Table',
  [frame],
  ['M3 9h18', 'write'],
  ['M3 14.5h18', 'write'],
  ['M10 9v11', 'partition'],
)
export const TagIcon = glyph('Tag',
  ['M3 5q0-2 2-2h7l9 9-9 9-9-9Z'],
  ['M9.5 8a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0', 'ping'],
)
export const TargetIcon = glyph('Target',
  [ring],
  ['M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0', 'ping'],
  ['M12 12h.1', 'dot'],
)
export const TelescopeIcon = glyph('Telescope',
  ['M3 12 18.2 2.8l2.4 4.4-16.2 7.4ZM14 5.3l2.1 3.9', 'scope'],
  ['M11.5 11.5 7 21m4.5-9.5L16 21'],
)
export const TerminalIcon = glyph('Terminal',
  ['M4 6l6.5 6L4 18', 'trace'],
  ['M13 18h7', 'cursor'],
)
export const TerminalWindowIcon = glyph('TerminalWindow',
  [frame],
  ['M7 9l3 3-3 3', 'trace'],
  ['M13 15h4', 'cursor'],
)
export const ThinkingIcon = glyph('Thinking',
  ['M7.5 3H16.5q4.5 0 4.5 4.5v3q0 4.5-4.5 4.5H7.5Q3 15 3 10.5v-3Q3 3 7.5 3Z'],
  ['!M9.15 9a1.15 1.15 0 1 1-2.3 0 1.15 1.15 0 1 1 2.3 0', 'dot'],
  ['!M13.15 9a1.15 1.15 0 1 1-2.3 0 1.15 1.15 0 1 1 2.3 0', 'dot'],
  ['!M17.15 9a1.15 1.15 0 1 1-2.3 0 1.15 1.15 0 1 1 2.3 0', 'dot'],
  ['!M7.85 18.2a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 1 1 2.5 0M4.8 20.8a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0'],
)
export const TimerIcon = glyph('Timer',
  ['M20 13.5a8 8 0 1 1-16 0 8 8 0 1 1 16 0M10 2h4m4 5 2-2'],
  ['M12 13.5l3-4', 'needle'],
)
export const ToolboxIcon = glyph('Toolbox',
  ['M4 3H9q1 0 1 1V9q0 1-1 1H4q-1 0-1-1V4q0-1 1-1ZM4 14H9q1 0 1 1V20q0 1-1 1H4q-1 0-1-1V15q0-1 1-1ZM21 6.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0'],
  ['M17.5 14v7M14 17.5h7', 'tile'],
)
export const TrashIcon = glyph('Trash',
  ['M5.5 8l1 11q.2 2 2 2h7q1.8 0 2-2l1-11'],
  ['M3 6h18M9 6V3h6v3', 'lid'],
  ['M10 10v7m4-7v7', 'collapse'],
)
export const TrendDownIcon = glyph('TrendDown',
  ['M2.5 7l6 6 4-3.5 8.8 9', 'trace'],
  ['M15 18.5h6.3V12', 'foldY'],
)
export const TrendUpIcon = glyph('TrendUp',
  ['M2.5 17l6-6 4 3.5 8.8-9', 'trace'],
  ['M15 5.5h6.3V12', 'foldY'],
)
export const UserIcon = glyph('User',
  ['M7 3H17q4 0 4 4V17q0 4-4 4H7q-4 0-4-4V7q0-4 4-4Z'],
  ['M8.5 9v2M15.5 9v2', 'blink'],
  ['M8.5 15l2 1.5h3l2-1.5', 'smile'],
)
export const UsersIcon = glyph('Users',
  ['M6 6H14q3 0 3 3V18q0 3-3 3H6q-3 0-3-3V9q0-3 3-3Z'],
  ['M7.5 12v2m5-2v2', 'blink'],
  ['M8 3h10q3 0 3 3v10', 'trace'],
)
export const WalletIcon = glyph('Wallet',
  ['M20 10V7H5a2 2 0 0 1 0-4h11M3 5v13q0 3 3 3h14v-4'],
  ['M21 12h-5a2 2 0 0 0 0 4h5Z', 'latch'],
)
export const WarningIcon = glyph('Warning',
  ['M12 3 22 20H2Z'],
  ['M12 9v4.5', 'alert'],
  ['M12 17v.1', 'dot'],
)
export const WarningCircleIcon = glyph('WarningCircle',
  [ring],
  ['M12 7.5v5.4', 'alert'],
  ['M12 16.5v.2', 'dot'],
)
export const WrenchIcon = glyph('Wrench',
  ['M15 3C10 2 7 6 8.5 11L4 16a3 3 0 0 0 4 4l5-5C18 16.5 22 13 21 8'],
  ['M21 8l-4 4-4-1-2-4 4-4', 'jaw'],
)
export const XIcon = glyph('X',
  ['M5.6 5.6l12.8 12.8', 'trace'],
  ['M18.4 5.6 5.6 18.4', 'trace'],
)
export const XCircleIcon = glyph('XCircle',
  [ring],
  ['M9 9l6 6', 'trace'],
  ['M15 9l-6 6', 'trace'],
)
export {
  ArrowCounterClockwiseIcon as ArrowCounterClockwise,
  CaretDownIcon as CaretDown,
  CaretRightIcon as CaretRight,
  CheckCircleIcon as CheckCircle,
  ClockIcon as Clock,
  CodeIcon as Code,
  DatabaseIcon as Database,
  EyeIcon as Eye,
  FileCsvIcon as FileCsv,
  FileDocIcon as FileDoc,
  FilePdfIcon as FilePdf,
  FileTextIcon as FileText,
  FileXlsIcon as FileXls,
  FolderOpenIcon as FolderOpen,
  ImageIcon as Image,
  ProhibitIcon as Prohibit,
  TerminalWindowIcon as TerminalWindow,
  TrashIcon as Trash,
  WarningIcon as Warning,
  WarningCircleIcon as WarningCircle,
  XIcon as X,
  XCircleIcon as XCircle,
}
