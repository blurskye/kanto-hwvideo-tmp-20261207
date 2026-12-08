//! Browser-independent page helpers shared by the native Firefox control plane.

use serde_json::Value;

use crate::errors::{bad_request, DaemonError};

pub const SNAPSHOT_SCRIPT: &str = r#"
(options) => {
  const root = options.selector ? document.querySelector(options.selector) : document.body || document.documentElement;
  if (!root) {
    return { url: location.href, title: document.title, elements: [] };
  }

  const interactiveSelector = [
    'a[href]', 'button', 'input', 'textarea', 'select', 'summary', 'iframe',
    '[role]', '[tabindex]:not([tabindex="-1"])', '[contenteditable="true"]'
  ].join(',');
  const contentSelector = [
    'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'main', 'nav', 'form', 'section',
    'article', 'table', 'ul', 'ol', 'li', 'p', 'label', 'a[href]', 'button',
    'input', 'textarea', 'select', 'summary', 'iframe', '[role]'
  ].join(',');

  const roleFor = (el) => {
    const explicit = el.getAttribute('role');
    if (explicit) return explicit;
    const tag = el.tagName.toLowerCase();
    if (tag === 'a' && el.hasAttribute('href')) return 'link';
    if (tag === 'button') return 'button';
    if (tag === 'textarea') return 'textbox';
    if (tag === 'select') return 'combobox';
    if (tag === 'iframe') return 'Iframe';
    if (tag === 'img') return 'img';
    if (tag === 'summary') return 'button';
    if (tag === 'table') return 'table';
    if (tag === 'form') return 'form';
    if (tag === 'nav') return 'navigation';
    if (tag === 'main') return 'main';
    if (tag === 'section') return 'section';
    if (tag === 'article') return 'article';
    if (tag === 'input') {
      const type = (el.getAttribute('type') || 'text').toLowerCase();
      if (['button', 'submit', 'reset'].includes(type)) return 'button';
      if (type === 'checkbox') return 'checkbox';
      if (type === 'radio') return 'radio';
      if (type === 'range') return 'slider';
      return 'textbox';
    }
    if (/^h[1-6]$/.test(tag)) return 'heading';
    return 'text';
  };

  const cssPath = (el) => {
    if (el.id) return `#${CSS.escape(el.id)}`;
    const parts = [];
    let node = el;
    while (node && node.nodeType === Node.ELEMENT_NODE && parts.length < 8) {
      const tag = node.tagName.toLowerCase();
      if (node.id) {
        parts.unshift(`#${CSS.escape(node.id)}`);
        break;
      }
      const parent = node.parentElement;
      if (!parent) {
        parts.unshift(tag);
        break;
      }
      const siblings = Array.from(parent.children).filter((child) => child.tagName === node.tagName);
      parts.unshift(siblings.length === 1 ? tag : `${tag}:nth-of-type(${siblings.indexOf(node) + 1})`);
      node = parent;
    }
    return parts.join(' > ');
  };

  const textOf = (el) => {
    const labelledBy = el.getAttribute('aria-labelledby');
    if (labelledBy) {
      const label = labelledBy.split(/\s+/).map((id) => document.getElementById(id)?.innerText || '').join(' ').trim();
      if (label) return label;
    }
    const nativeLabel = Array.from(el.labels || []).map((label) => label.innerText || label.textContent || '').join(' ').trim();
    return (
      el.getAttribute('aria-label') ||
      nativeLabel ||
      el.getAttribute('alt') ||
      el.getAttribute('title') ||
      el.getAttribute('placeholder') ||
      el.getAttribute('name') ||
      (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement ? el.value : el.getAttribute('value')) ||
      el.innerText ||
      el.textContent ||
      ''
    ).replace(/\s+/g, ' ').trim();
  };

  const isVisible = (el) => {
    const style = window.getComputedStyle(el);
    if (style.visibility === 'hidden' || style.display === 'none') return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };

  const selector = options.interactive ? interactiveSelector : contentSelector;
  let nodes = Array.from(root.querySelectorAll(selector)).filter(isVisible);
  if (options.compact) {
    nodes = nodes.filter((el) => textOf(el) || el.matches(interactiveSelector));
  }
  nodes = nodes.slice(0, 400);

  // Structural fingerprint (FNV-1a over ancestor chain + tag + children +
  // identity attrs — deliberately text-free so a re-render that preserves
  // structure but changes text keeps the SAME fingerprint).
  const fingerprintOf = (el) => {
    let chain = '';
    let node = el.parentElement;
    let depth = 0;
    while (node && node.parentElement && depth < 8) {
      chain += node.tagName + '|' + node.children.length + '|' + (node.id ? '#' + node.id : '');
      node = node.parentElement;
      depth++;
    }
    const s = chain + '|' + el.tagName + '|' + el.children.length + '|' + (el.id ? '#' + el.id : '')
      + '|' + (el.getAttribute('type') || '') + '|' + (el.getAttribute('name') || '')
      + '|' + (el.getAttribute('role') || '');
    let h = 0x811c9dc5;
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return 'fp' + h.toString(16);
  };

  const elements = nodes.map((el, index) => {
    const rect = el.getBoundingClientRect();
    const type = el.getAttribute('type') || undefined;
    const href = options.urls ? (el.href || el.getAttribute('href') || undefined) : undefined;
    const role = roleFor(el);
    const name = textOf(el).slice(0, 240);
    return {
      ref: `@e${index + 1}`,
      role,
      name,
      selector: cssPath(el),
      fp: fingerprintOf(el),
      sig: `${el.tagName.toLowerCase()}|${role}|${name}`,
      type,
      label: Array.from(el.labels || []).map((label) => label.innerText || label.textContent || '').join(' ').replace(/\s+/g, ' ').trim().slice(0, 240) || undefined,
      testId: el.getAttribute('data-testid') || undefined,
      placeholder: el.getAttribute('placeholder') || undefined,
      href,
      states: {
        disabled: Boolean(el.disabled || el.hasAttribute('disabled') || el.getAttribute('aria-disabled') === 'true'),
        checked: typeof el.checked === 'boolean' ? el.checked : Boolean(el.hasAttribute('checked') || el.getAttribute('aria-checked') === 'true'),
        expanded: el.getAttribute('aria-expanded')
      },
      box: { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) }
    };
  });

  return {
    url: location.href,
    title: document.title,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    scroll: { x: window.scrollX, y: window.scrollY },
    elements
  };
}
"#;

pub fn required_str(payload: &Value, key: &str) -> Result<String, DaemonError> {
    payload
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| bad_request(format!("{key} must be a non-empty string")))
}

pub fn uuid4() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{:016x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        nanos,
        (nanos >> 16) as u16,
        (nanos >> 8) as u16 & 0xFFF,
        (nanos >> 4) as u16,
        (nanos >> 20) as u64 & 0xFFFF_FFFF_FFFF
    )
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    if !pattern.contains('*') {
        return text.contains(pattern);
    }
    glob_match_inner(pattern.as_bytes(), text.as_bytes())
}

fn glob_match_inner(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (usize::MAX, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star_p = p;
            star_t = t;
            p += 1;
        } else if star_p != usize::MAX {
            p = star_p + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matching() {
        assert!(glob_match("*example*", "https://example.test/path"));
        assert!(glob_match("https://*.test/*", "https://example.test/path"));
        assert!(glob_match("example", "https://example.test/path"));
        assert!(!glob_match(
            "https://other.test/*",
            "https://example.test/path"
        ));
    }
}
