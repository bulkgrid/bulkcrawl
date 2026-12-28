// HTML5 parsing and neutral tree serialization only. All crawler rules are Rust.
function (html) {
  const parser = new DOMParser();
  function tree(node) {
    const children = node.localName === 'template' ? node.content.childNodes : node.childNodes;
    const result = {
      nodeType: node.nodeType,
      name: node.localName || (node.nodeType === 10 ? node.name : ''),
      value: node.nodeValue || '',
      attrs: node.attributes ? Array.from(node.attributes, a => [a.name, a.value]) : [],
      // DOMParser disables scripting, while the reference HTML5 parser has it
      // enabled. In the latter mode noscript contents are raw text, not links.
      children: node.localName === 'noscript'
        ? [{nodeType: 3, name: '', value: node.innerHTML, attrs: [], children: []}]
        : Array.from(children, tree),
    };
    if (node.localName === 'iframe' && node.getAttribute('srcdoc')) {
      result.srcdoc = tree(parser.parseFromString(node.getAttribute('srcdoc'), 'text/html'));
    }
    return result;
  }
  return tree(parser.parseFromString(html, 'text/html'));
}
