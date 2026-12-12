import { expect, test } from '@playwright/test';
import { createCefBridge } from '../src/cef';

test('native resize translates overlayHeight to overlay_height', async () => {
  const sent: unknown[] = [];
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    ResizeObserver: globalThis.ResizeObserver,
    MutationObserver: globalThis.MutationObserver,
  };

  Object.assign(globalThis, {
    window: {
      cefQuery: ({request, onSuccess}: {request: string; onSuccess: (value: string) => void}) => {
        sent.push(JSON.parse(request));
        onSuccess('{}');
      },
    },
    document: {getElementById: () => ({})},
    ResizeObserver: class { disconnect() {} observe() {} },
    MutationObserver: class { disconnect() {} observe() {} },
  });

  try {
    const bridge = createCefBridge();
    bridge.dispatch({type: 'resize', height: 120, overlayHeight: 270});
    await new Promise(resolve => setImmediate(resolve));

    expect(sent).toContainEqual({type: 'resize', height: 120, overlay_height: 270});
    const resize = sent.find(request =>
      typeof request === 'object' && request !== null && 'type' in request && request.type === 'resize');
    expect(resize).not.toHaveProperty('overlayHeight');
  } finally {
    Object.assign(globalThis, previous);
  }
});
