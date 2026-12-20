// The two preview versions differ only in the chart the user edited.
function monthlyReport(kind: 'line' | 'bar') {
  return JSON.stringify({
    schemaVersion: 1,
    root: {
      id: 'report',
      type: 'Page',
      title: '六月收入增长 10.6%，季度目标仍差 1.53 万元',
      subtitle: '六月经营月报  ·  演示数据  ·  各项增幅均与五月相比',
      children: [
        {
          id: 'kpis', type: 'Grid', columns: 3, gap: 'md',
          children: [
            { id: 'revenue', type: 'Metric', label: '收入', value: 86400, unit: '元', delta: '+10.6%', deltaTone: 'positive' },
            { id: 'orders', type: 'Metric', label: '订单', value: 1080, unit: '单', delta: '+8.0%', deltaTone: 'positive' },
            { id: 'aov', type: 'Metric', label: '客单价', value: 80, unit: '元', delta: '+2.4%', deltaTone: 'positive' },
          ],
        },
        {
          id: 'trend', type: 'Chart',
          spec: {
            schemaVersion: 1, kind, title: '第二季度月收入', unit: '元', showLegend: false,
            categories: ['四月', '五月', '六月'],
            series: [{ name: '收入', values: [70200, 78100, 86400] }],
          },
        },
        {
          id: 'goal-rev', type: 'Progress', label: '季度目标完成度',
          value: 234700, max: 250000, unit: '元', showValue: true,
        },
        {
          id: 'channel-table', type: 'Table', caption: '官网直营贡献了六月收入的 56%',
          columns: [
            { key: 'channel', label: '销售渠道' },
            { key: 'revenue', label: '收入（元）', align: 'right' },
            { key: 'share', label: '占比', align: 'right' },
            { key: 'orders', label: '订单数', align: 'right' },
          ],
          rows: [
            { channel: '官网直营', revenue: 48400, share: '56.0%', orders: 590 },
            { channel: '合作分销', revenue: 24000, share: '27.8%', orders: 300 },
            { channel: '社群推荐', revenue: 14000, share: '16.2%', orders: 190 },
          ],
        },
      ],
    },
  })
}

export const monthlyReportJson = monthlyReport('line')
export const monthlyReportBarJson = monthlyReport('bar')
