// SPDX-License-Identifier: GPL-3.0-or-later
// The Performance page: what Browsella's processes use now, with a short trend.
// It measures only while it is open.
import { useEffect, useState } from 'react';
import type { BrowserBridge, PerformanceReading, Tab } from './bridge';
import { tabLabel } from './tab-strip';

const EVERY_MS = 2000;
const KEEP = 30; // one minute of readings

const mib = (kib: number) => kib >= 1024 * 1024 ? `${(kib / 1024 / 1024).toFixed(1)} GB` : `${Math.round(kib / 1024)} MB`;

function Trend({values, label, unit}: {values: number[]; label: string; unit: string}) {
  const max = Math.max(1, ...values);
  const points = values.map((v, i) => `${(i / (KEEP - 1)) * 100},${30 - (v / max) * 28}`).join(' ');
  return <svg className="perf-trend" viewBox="0 0 100 30" preserveAspectRatio="none" role="img"
    aria-label={`${label} over the last ${values.length * EVERY_MS / 1000} seconds, peak ${Math.round(max)} ${unit}`}>
    {values.length > 1 && <polyline points={points} fill="none" stroke="currentColor" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />}
  </svg>;
}

export function PerformancePage({bridge, tabs}: {bridge: BrowserBridge; tabs: readonly Tab[]}) {
  const [reading, setReading] = useState<PerformanceReading | null>(null);
  const [trend, setTrend] = useState<{memory: number[]; cpu: number[]}>({memory: [], cpu: []});
  useEffect(() => {
    let live = true;
    const read = async () => {
      const next = await bridge.performance();
      if (!live || !next) return;
      setReading(next);
      const memory = next.processes.reduce((sum, p) => sum + (p.pssKib ?? 0), 0) / 1024;
      const cpu = next.processes.reduce((sum, p) => sum + (p.cpu ?? 0), 0);
      setTrend(old => ({memory: [...old.memory, memory].slice(-KEEP), cpu: [...old.cpu, cpu].slice(-KEEP)}));
    };
    void read();
    const timer = setInterval(read, EVERY_MS);
    return () => { live = false; clearInterval(timer); };
  }, [bridge]);
  if (!reading) return <p className="page-empty">Measuring…</p>;
  const totalKib = reading.processes.reduce((sum, p) => sum + (p.pssKib ?? 0), 0);
  const cpuKnown = reading.processes.some(p => p.cpu != null);
  const totalCpu = reading.processes.reduce((sum, p) => sum + (p.cpu ?? 0), 0);
  const kinds = new Map<string, {count: number; kib: number; cpu: number}>();
  for (const p of reading.processes) {
    const row = kinds.get(p.kind) ?? {count: 0, kib: 0, cpu: 0};
    kinds.set(p.kind, {count: row.count + 1, kib: row.kib + (p.pssKib ?? 0), cpu: row.cpu + (p.cpu ?? 0)});
  }
  return <div className="perf-page">
    <section className="settings-section perf-totals" aria-label="Totals">
      <div className="perf-total"><span>Memory</span><strong>{mib(totalKib)}</strong><Trend values={trend.memory} label="Memory" unit="MB" /></div>
      <div className="perf-total"><span>CPU</span><strong>{cpuKnown ? `${totalCpu.toFixed(1)}%` : '…'}</strong><Trend values={trend.cpu} label="CPU" unit="%" /></div>
      <p className="settings-note">Memory counts each shared page once, split between the processes that share it (PSS). CPU is the share of one core, so it can pass 100% on several cores. Nothing is measured while this page is closed.</p>
    </section>
    <section className="settings-section" aria-label="Processes">
      <h2>Processes</h2>
      <table className="perf-table">
        <thead><tr><th scope="col">Kind</th><th scope="col">Processes</th><th scope="col">Memory</th><th scope="col">CPU</th></tr></thead>
        <tbody>{[...kinds].sort((a, b) => b[1].kib - a[1].kib).map(([kind, row]) => <tr key={kind}>
          <th scope="row">{kind}</th><td>{row.count}</td><td>{mib(row.kib)}</td><td>{cpuKnown ? `${row.cpu.toFixed(1)}%` : '…'}</td>
        </tr>)}</tbody>
      </table>
      <p className="settings-note">Pages from one site can share a process, so a process row is not one tab.</p>
    </section>
    <section className="settings-section" aria-label="Tabs">
      <h2>Tabs</h2>
      <table className="perf-table">
        <thead><tr><th scope="col">Tab</th><th scope="col">JavaScript memory</th><th scope="col" aria-label="End process" /></tr></thead>
        <tbody>{reading.tabs.map(row => {
          const tab = tabs.find(t => t.id === row.id);
          return <tr key={row.id}>
            <th scope="row">{tab ? tabLabel(tab) : `Tab ${row.id}`}</th>
            <td>{row.frozen ? 'Frozen' : row.jsHeapBytes != null ? mib(row.jsHeapBytes / 1024) : row.measured ? 'Not loaded' : '…'}</td>
            <td>{!row.frozen && row.jsHeapBytes != null && <button type="button" className="perf-end"
              aria-label={`End ${tab ? tabLabel(tab) : 'tab'}`} title="Ends this tab's page process; reload to bring it back"
              onClick={() => bridge.dispatch({type: 'endTab', id: row.id})}>End</button>}</td>
          </tr>;
        })}</tbody>
      </table>
      <p className="settings-note">An estimate: the page's own JavaScript heap, without images, layout and the process it shares.</p>
    </section>
  </div>;
}
