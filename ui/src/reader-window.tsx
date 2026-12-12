// SPDX-License-Identifier: GPL-3.0-or-later
import { createRoot } from 'react-dom/client';
import { useEffect, useState } from 'react';
import { ReaderDisplay } from './reader-display';
import { extractArticle } from './reader';
import type { Article } from './reader';
import 'glisse/styles.css';
import './style.css';
import { bindGlisseTheme } from './appearance';

bindGlisseTheme();

function currentTheme() {
  return document.documentElement.dataset.theme ?? 'light';
}

function ReaderWindow() {
  const [article, setArticle] = useState<Article | null>();
  const [appTheme, setAppTheme] = useState(currentTheme);
  useEffect(() => {
    const updateTheme = () => setAppTheme(currentTheme());
    updateTheme();
    window.addEventListener('browsella-theme', updateTheme);
    return () => window.removeEventListener('browsella-theme', updateTheme);
  }, []);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') window.close();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    fetch('./article.json', {signal: controller.signal}).then(async response => {
      if (!response.ok) return null;
      const data: unknown = await response.json();
      if (typeof data !== 'object' || data === null || !('html' in data) || typeof data.html !== 'string') return null;
      return extractArticle(data.html);
    }).then(setArticle).catch(() => {
      if (!controller.signal.aborted) setArticle(null);
    });
    return () => controller.abort();
  }, []);

  return <ReaderDisplay article={article} standalone appTheme={appTheme} />;
}

createRoot(document.getElementById('root')!).render(<ReaderWindow />);
