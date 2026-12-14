// SPDX-License-Identifier: GPL-3.0-or-later
// First-launch setup: a few steps, each skippable, reopenable from Settings.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from 'glisse';

export interface SetupStep { title: string; intro: string; body: ReactNode }

export function SetupPage({steps, onDone}: {steps: readonly SetupStep[]; onDone: () => void}) {
  const [at, setAt] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  // Each step's heading takes focus, so a screen reader hears where it is.
  useEffect(() => { heading.current?.focus(); }, [at]);
  const step = steps[at];
  const last = at === steps.length - 1;
  return <main className="settings-page setup-page" aria-label="Setup">
    <div className="settings-header">
      <div className="settings-title"><h1>Welcome to Browsella</h1></div>
      <div className="actions"><Button size="sm" onClick={onDone}>Skip setup</Button></div>
    </div>
    <ol className="setup-steps" aria-label="Steps">
      {steps.map((s, i) => <li key={s.title} aria-current={i === at ? 'step' : undefined} data-done={i < at ? 'true' : undefined}>
        <button type="button" onClick={() => setAt(i)}>{s.title}</button>
      </li>)}
    </ol>
    <section className="settings-section setup-step" aria-labelledby="setup-step-title">
      <h2 id="setup-step-title" ref={heading} tabIndex={-1}>{step.title}</h2>
      <p className="settings-note setup-intro">{step.intro}</p>
      {step.body}
    </section>
    <div className="setup-nav">
      <Button size="md" disabled={at === 0} onClick={() => setAt(at - 1)}>Back</Button>
      <span className="setup-count" aria-hidden="true">{at + 1} of {steps.length}</span>
      <Button size="md" variant="filled" onClick={() => last ? onDone() : setAt(at + 1)}>{last ? 'Start browsing' : 'Next'}</Button>
    </div>
  </main>;
}
