function createHiddenTextarea(text: string): HTMLTextAreaElement {
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
  return area;
}

function runExecCopy(): boolean {
  try {
    return typeof document.execCommand === 'function' && document.execCommand('copy');
  } catch {
    return false;
  }
}

function fallbackCopyText(text: string): boolean {
  const area = createHiddenTextarea(text);
  document.body.appendChild(area);
  area.select();
  try {
    return runExecCopy();
  } finally {
    area.remove();
  }
}

async function tryClipboardApi(text: string): Promise<boolean> {
  if (!navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export async function copyToClipboard(text: string): Promise<boolean> {
  if (!text) return false;
  return (await tryClipboardApi(text)) || fallbackCopyText(text);
}
