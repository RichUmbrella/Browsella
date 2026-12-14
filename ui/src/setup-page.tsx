// SPDX-License-Identifier: GPL-3.0-or-later
// First-launch setup: a few steps, each skippable, reopenable from Settings.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Button, Glass } from 'glisse';
import { EASE, motionMs } from './motion';

export interface SetupStep { title: string; intro: string; body: ReactNode }

export function SetupPage({steps, onDone}: {steps: readonly SetupStep[]; onDone: () => void}) {
  const [at, setAt] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  // Each step's heading takes focus, so a screen reader hears where it is.
  useEffect(() => { heading.current?.focus({preventScroll: true}); }, [at]);
  // Steps differ in height: the card grows or shrinks to the next one.
  const card = useRef<HTMLDivElement>(null);
  const height = useRef(0);
  useLayoutEffect(() => {
    const node = card.current!;
    node.parentElement!.scrollTop = 0;
    const was = height.current, now = height.current = node.offsetHeight;
    const options = {duration: motionMs(240), easing: EASE};
    if (!was) return;
    node.animate([{height: `${was}px`, overflow: 'hidden'}, {height: `${now}px`, overflow: 'hidden'}], options);
    node.querySelector('.setup-body')?.animate([{opacity: 0}, {opacity: 1}], options);
  }, [at]);
  const step = steps[at];
  const last = at === steps.length - 1;
  return <main className="setup-page" aria-label="Setup">
    <Glass ref={card} variant="regular" className="setup-card">
      <header className="setup-head">
        <img className="setup-logo" src="media/logo.png" alt="" />
        <h1>Welcome to Browsella</h1>
        <h2 id="setup-step-title" ref={heading} tabIndex={-1}>{step.title}</h2>
        <p className="setup-intro">{step.intro}</p>
      </header>
      <section className="setup-body" aria-labelledby="setup-step-title">{step.body}</section>
      <footer className="setup-nav">
        <Button size="md" className="setup-back" disabled={at === 0} onClick={() => setAt(at - 1)}>Back</Button>
        <ol className="setup-dots" aria-label="Steps">
          {steps.map((s, i) => <li key={s.title}>
            <button type="button" aria-current={i === at ? 'step' : undefined} aria-label={`Step ${i + 1} of ${steps.length}: ${s.title}`}
              title={s.title} onClick={() => setAt(i)} />
          </li>)}
        </ol>
        <Button size="md" variant="filled" onClick={() => last ? onDone() : setAt(at + 1)}>{last ? 'Start browsing' : 'Continue'}</Button>
      </footer>
    </Glass>
    <button type="button" className="setup-skip" onClick={onDone}>Skip setup</button>
  </main>;
}
