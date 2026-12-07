/**
 * The one column grid of `ak-program-table` (webui-visual-system: 程序表列宽
 * 跨路由一致). The dashboard's single grouped table and an app overview's
 * table both read this list, so the same column always resolves to the same
 * width — switching routes cannot make the boundaries jump.
 *
 * Widths come from the shared tokens (`styles/tokens.css`); the name column
 * carries no width so it absorbs the remaining space.
 */

export interface ProgramColumn {
  /** Stable key for tests and `data-col` hooks. */
  key: 'name' | 'status' | 'restarts' | 'uptime' | 'cpu' | 'mem' | 'out' | 'err' | 'ops'
  /** Header label; the ops column is a reserved slot with no label. */
  label: string
  /** Column width token, or null for the flexible name column. */
  width: string | null
  /** Right-aligned, tabular figures. */
  num?: boolean
  /** The reserved row-tail action slot. */
  ops?: boolean
}

export const PROGRAM_COLUMNS: readonly ProgramColumn[] = [
  { key: 'name', label: '程序', width: null },
  { key: 'status', label: '状态', width: 'var(--ak-col-status)' },
  { key: 'restarts', label: '重启', width: 'var(--ak-col-count)', num: true },
  { key: 'uptime', label: '运行时长', width: 'var(--ak-col-uptime)', num: true },
  { key: 'cpu', label: 'CPU', width: 'var(--ak-col-cpu)', num: true },
  { key: 'mem', label: '内存', width: 'var(--ak-col-mem)', num: true },
  { key: 'out', label: '输出/秒', width: 'var(--ak-col-rate)', num: true },
  { key: 'err', label: '错误/秒', width: 'var(--ak-col-rate)', num: true },
  { key: 'ops', label: '', width: 'var(--ak-col-ops)', ops: true },
] as const
