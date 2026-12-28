//! HTML5 tree construction directly into our owned nodes. A completed branch
//! moves into its parent when the next sibling arrives. Documents that require
//! moving an already attached branch use the general, reparentable RcDom sink.
use super::{Node, tokens};
use html5ever::{
    Attribute, ExpandedName, QualName,
    tendril::StrTendril,
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilder, TreeSink},
};
use std::cell::{Cell, RefCell};

#[derive(Clone)]
struct Handle {
    id: usize,
    name: Option<QualName>,
    integration: bool,
}

struct Builder {
    open: RefCell<Vec<(usize, Node)>>,
    next: Cell<usize>,
    pending: RefCell<Option<(usize, Node)>>,
    retry: Cell<bool>,
}

fn push(parent: &mut Node, child: Node) {
    if parent.children.is_empty() {
        parent.children.reserve_exact(1);
    }
    parent.children.push(child);
}

fn close_to(open: &mut Vec<(usize, Node)>, id: usize) -> bool {
    while open.last().is_some_and(|(key, _)| *key != id) {
        if open.len() == 1 {
            return false;
        }
        let (_, mut child) = open.pop().unwrap();
        if child.name == "iframe"
            && let Some(src) = child.attr("srcdoc").filter(|s| !s.is_empty())
        {
            child.srcdoc = Some(Box::new(super::parse(src)));
        }
        push(&mut open.last_mut().unwrap().1, child);
    }
    true
}

impl Builder {
    fn new_handle(&self, name: Option<QualName>, node: Node, integration: bool) -> Handle {
        let id = self.next.get();
        self.next.set(id + 1);
        if self.pending.replace(Some((id, node))).is_some() {
            self.retry.set(true);
        }
        Handle {
            id,
            name,
            integration,
        }
    }
    fn unsupported(&self) {
        self.retry.set(true);
    }
}

impl TreeSink for Builder {
    type Handle = Handle;
    type Output = Option<Node>;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Self::Output {
        if self.retry.get() || self.pending.into_inner().is_some() {
            return None;
        }
        let mut open = self.open.into_inner();
        close_to(&mut open, 0);
        Some(open.pop()?.1)
    }
    fn parse_error(&self, _: std::borrow::Cow<'static, str>) {}
    fn get_document(&self) -> Handle {
        Handle {
            id: 0,
            name: None,
            integration: false,
        }
    }
    fn elem_name<'a>(&'a self, h: &'a Handle) -> ExpandedName<'a> {
        h.name.as_ref().expect("element handle").expanded()
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        if flags.template || &*name.local == "selectedcontent" {
            self.unsupported();
        }
        let node = Node {
            node_type: 1,
            name: name.local.clone().into(),
            attrs: attrs
                .into_iter()
                .map(|a| {
                    let key = if let Some(prefix) = a.name.prefix.filter(|p| !p.is_empty()) {
                        format!("{prefix}:{}", a.name.local).into()
                    } else {
                        a.name.local.into()
                    };
                    (key, a.value.as_ref().into())
                })
                .collect(),
            ..Default::default()
        };
        self.new_handle(
            Some(name),
            node,
            flags.mathml_annotation_xml_integration_point,
        )
    }
    fn create_comment(&self, text: StrTendril) -> Handle {
        self.new_handle(
            None,
            Node {
                node_type: 8,
                value: text.as_ref().into(),
                ..Default::default()
            },
            false,
        )
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Handle {
        self.unsupported();
        self.new_handle(None, Node::default(), false)
    }
    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        if self.retry.get() {
            return;
        }
        let mut open = self.open.borrow_mut();
        if !close_to(&mut open, parent.id) {
            return self.unsupported();
        }
        match child {
            NodeOrText::AppendNode(h) => {
                if let Some((id, node)) = self.pending.take()
                    && id == h.id
                {
                    open.push((id, node));
                } else {
                    self.unsupported();
                }
            }
            NodeOrText::AppendText(text) => {
                let parent = &mut open.last_mut().unwrap().1;
                if let Some(last) = parent.children.last_mut().filter(|n| n.node_type == 3) {
                    last.value.push_str(&text);
                } else {
                    push(
                        parent,
                        Node {
                            node_type: 3,
                            value: text.as_ref().into(),
                            ..Default::default()
                        },
                    );
                }
            }
        }
    }
    fn append_doctype_to_document(&self, name: StrTendril, _: StrTendril, _: StrTendril) {
        let mut open = self.open.borrow_mut();
        close_to(&mut open, 0);
        push(
            &mut open[0].1,
            Node {
                node_type: 10,
                name: (&*name).into(),
                ..Default::default()
            },
        );
    }
    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        x.id == y.id
    }
    fn is_mathml_annotation_xml_integration_point(&self, h: &Handle) -> bool {
        h.integration
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_based_on_parent_node(&self, _: &Handle, _: &Handle, _: NodeOrText<Handle>) {
        self.unsupported();
    }
    fn get_template_contents(&self, h: &Handle) -> Handle {
        self.unsupported();
        h.clone()
    }
    fn append_before_sibling(&self, _: &Handle, _: NodeOrText<Handle>) {
        self.unsupported();
    }
    fn add_attrs_if_missing(&self, _: &Handle, _: Vec<Attribute>) {
        self.unsupported();
    }
    fn remove_from_parent(&self, _: &Handle) {
        self.unsupported();
    }
    fn reparent_children(&self, _: &Handle, _: &Handle) {
        self.unsupported();
    }
}

pub(super) fn parse(html: &str) -> Option<Node> {
    let builder = TreeBuilder::new(
        Builder {
            open: RefCell::new(vec![(
                0,
                Node {
                    node_type: 9,
                    ..Default::default()
                },
            )]),
            next: Cell::new(1),
            pending: RefCell::new(None),
            retry: Cell::new(false),
        },
        Default::default(),
    );
    tokens::feed::<false>(html, &builder, || true, || builder.sink.retry.get())?;
    builder.sink.finish()
}
