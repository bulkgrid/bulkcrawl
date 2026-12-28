({selector, index, op, name, options}) => {
  const matches = Array.from(document.querySelectorAll(selector));
  const selected = index == null ? matches : [matches.at(index)].filter(Boolean);
  const done = value => ({ready:true, value});
  if (op === 'count') return done(selected.length);
  if (op === 'allTextContents') return done(selected.map(node => node.textContent ?? ''));
  if (selected.length > 1) throw Error('strict mode violation: ' + selector + ' resolved to ' + selected.length + ' elements');
  const node = selected[0];
  const rect = node?.getBoundingClientRect();
  const visible = !!(rect?.width && rect.height && getComputedStyle(node).visibility === 'visible');
  if (op === 'isVisible') return done(visible);
  if (op === 'waitFor') return {ready:({attached:!!node, detached:!node, visible, hidden:!visible})[options?.state ?? 'visible']};
  if (!node) return {ready:false};
  switch (op) {
    case 'getAttribute': return done(node.getAttribute(name));
    case 'textContent': case 'innerText': return done(node[op]);
    case 'click': {
      if (!visible || node.matches(':disabled')) return {ready:false};
      node.scrollIntoView({block:'center', inline:'center', behavior:'instant'});
      const box = node.getBoundingClientRect();
      const x = (Math.max(0,box.left) + Math.min(innerWidth,box.right))/2;
      const y = (Math.max(0,box.top) + Math.min(innerHeight,box.bottom))/2;
      return {ready:node.contains(document.elementFromPoint(x,y)), x, y};
    }
    case 'fill': {
      if (!visible || node.matches(':disabled') || node.readOnly) return {ready:false};
      node.focus();
      if (node.isContentEditable) {
        const range = document.createRange();
        range.selectNodeContents(node);
        const selection = getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      } else if (typeof node.select === 'function') node.select();
      else throw Error('Element is not editable');
      return done(null);
    }
  }
}
