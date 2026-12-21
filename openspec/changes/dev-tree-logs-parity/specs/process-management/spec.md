# process-management Delta: dev-tree-logs-parity

## MODIFIED Requirements

### Requirement: 优雅停止

对运行中的程序发出停止请求时，appkeeper SHALL 先向程序的整棵进程树请求优雅终止（Unix 上向该程序的进程组发送 SIGTERM），并以 `stop_timeout` 作为整棵树的优雅等待预算：等待直接子进程被回收**且**组内（Windows 为作业对象内）不再有任何进程。达到 `stop_timeout` 后 SHALL 强制终止整棵树（Unix 上向进程组发送 SIGKILL，Windows 上终止作业对象/进程），并等待至多 5 秒让树退出；强制等待仍未清空（不可杀状态等）时 SHALL 记录告警并继续。停止完成后程序 SHALL 进入 `stopped` 并记录是否使用了强制终止。

#### Scenario: 进程在超时内自行退出

- **WHEN** 对运行中的程序发出 stop，进程在 `stop_timeout` 内响应 SIGTERM 退出
- **THEN** 程序进入 `stopped`，未使用强制终止

#### Scenario: 进程无视优雅信号被强杀

- **WHEN** 进程在 `stop_timeout` 内未退出
- **THEN** appkeeper 强制终止该进程，程序仍进入 `stopped`，且记录使用了强制终止

#### Scenario: 直接子进程先退但孙进程仍在时不提前返回

- **WHEN** 程序的直接子进程响应 SIGTERM 立即退出，但其派生的孙进程仍在同一进程组内运行
- **THEN** 停止不会因直接子进程已回收而提前完成：继续等待至孙进程退出或到达 `stop_timeout`，超时则连同孙进程一并强杀后再进入 `stopped`

#### Scenario: 强杀后等待组清空

- **WHEN** 程序的进程组在 `stop_timeout` 后被 SIGKILL
- **THEN** appkeeper 等待该进程组不再有任何进程（至多 5 秒）后才使程序进入 `stopped`

### Requirement: 进程树清理

守护进程与 `ak dev` 退出时 MUST NOT 遗留存活的受管进程树。每个受管程序（含 `ak dev` 的单程序）SHALL 运行在独立进程组（Unix）或作业对象（Windows）中；停止时终止整组/整个作业并等待其清空。程序自然退出（非停止请求）时，若其进程组/作业内仍有残留成员，appkeeper SHALL 按与停止相同的顺序（先优雅终止、超时后强杀、等待清空）清理后再判定该程序终态或执行重启。在 Windows 上，即使 appkeeper 被强制杀死，作业对象的 kill-on-close 仍 SHALL 由内核回收整棵子进程树。自行脱离进程组的后代（如 `setsid`）与自定义动作启动的进程不属于受管进程树，不在本保证范围内。

#### Scenario: 守护进程被强制杀死后无孤儿（Windows）

- **WHEN** 在 Windows 上守护进程被外部强杀
- **THEN** 其子进程树在守护进程死亡后被内核一并终止

#### Scenario: 孙进程不残留

- **WHEN** 被守护的程序又派生了子进程，随后该程序被 stop
- **THEN** 该程序派生的孙进程在停止完成前已退出，不继续存活

#### Scenario: 自然退出清理残留进程组

- **WHEN** 某程序直接子进程以退出码 0 自行结束，但其派生的孙进程仍在同组内存活
- **THEN** appkeeper 先清理该组残留（优雅终止 → 超时强杀 → 等待清空），随后才记录该程序的终态或按重启策略重启，孙进程不在重启后的运行期间继续存活

#### Scenario: ak dev 单程序也拥有独立进程组

- **WHEN** `ak dev` 以单程序声明运行并在终端形态下启动该程序
- **THEN** 该程序及其后代处于独立于 `ak dev` 的进程组（Windows 为独立作业对象）中，停止与退出时按整棵树等待清空
