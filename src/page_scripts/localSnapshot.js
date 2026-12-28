(() => {
  const selector = element => {
    if (element.id && document.querySelectorAll('#' + CSS.escape(element.id)).length === 1)
      return '#' + CSS.escape(element.id);
    const parts = [];
    for (let node = element; node && node.nodeType === 1; node = node.parentElement) {
      let part = node.localName;
      if (node.parentElement) {
        const siblings = [...node.parentElement.children].filter(other => other.localName === part);
        if (siblings.length > 1) part += ':nth-of-type(' + (siblings.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
    }
    return parts.join(' > ');
  };
  const text = document.body?.innerText || '';
  const elements = [...document.querySelectorAll('a,button,input,textarea,select,[role="button"],[contenteditable="true"]')]
    .filter(element => element.getClientRects().length && getComputedStyle(element).visibility !== 'hidden');
  return {
    url: location.href,
    title: document.title,
    readyState: document.readyState,
    text: text.slice(0, 20000),
    textTruncated: text.length > 20000,
    elements: elements.slice(0, 200).map(element => ({
      selector: selector(element), tag: element.localName,
      role: element.getAttribute('role'), type: element.getAttribute('type'),
      name: (element.getAttribute('aria-label') || element.innerText || element.getAttribute('placeholder') || element.getAttribute('name') || '').slice(0, 200),
      disabled: Boolean(element.disabled)
    })),
    elementsTruncated: elements.length > 200
  };
})()
