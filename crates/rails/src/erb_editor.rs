//! A designer of Rails views (`.html.erb`), in the manner of RAD tools: a
//! palette of components, a wireframe of the view to select them in and
//! drag them onto, and an inspector of the selected element's properties.
//!
//! Herb parses the view. Every change is an edit of the view's code where
//! the change is, so the rest of its formatting stays as it was, and undo
//! and the code view follow along.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ops::Range,
    path::PathBuf,
    rc::Rc,
};

use util::collections::FxHashMap as HashMap;

use anyhow::Result;
use editor::{
    CompletionProvider, DraggedText, Editor, EditorElement, EditorStyle, SelectionEffects,
    scroll::Autoscroll,
};
use gpui::{
    Action as _, Anchor, AnyElement, AnyView, App, ClickEvent, ClipboardItem, Context,
    DefiniteLength, DismissEvent, Div, DragMoveEvent, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable, Font, FontWeight, Hsla, KeyContext, ManagedView, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Render, ScrollHandle, SharedString, Subscription, Task, WeakEntity,
    Window, actions, anchored, canvas, deferred, px, relative,
};
use herb::{
    AnyNode, Location, Token,
    nodes::{ERBEndNode, HTMLElementNode},
    union_types::{
        ERBElseNodeOrERBIfNode,
        ERBEndNodeOrHTMLCloseTagNodeOrHTMLOmittedCloseTagNodeOrHTMLVirtualCloseTagNode,
        ERBOpenTagNodeOrHTMLConditionalOpenTagNodeOrHTMLOpenTagNode,
    },
};
use language::{Buffer, BufferEvent, HighlightedText, Point, ToOffset as _};
use project::{
    Completion, CompletionDisplayOptions, CompletionResponse, CompletionSource, Project,
};
use ui::{
    ButtonLike, Checkbox, ContextMenu, PopoverMenu, ScrollAxes, Scrollbars, Switch, ToggleState,
    Tooltip, WithScrollbar as _, prelude::*,
};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, OpenOptions, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::{
    color_picker::ColorPicker,
    controller_action::{self, ActionLocation},
    css,
    layout_picker::{self, LayoutPicker},
    locale_editor::{self, humanize},
    palette_item_dialog::{
        self, APP_PALETTE_FILE, DEFAULT_CATEGORY, PaletteItem, PaletteItemDialog, PaletteScope,
        palette_icon, parse_palette_items, unique_name, user_palette_path, write_palette_items,
    },
    project_facts::{self, ProjectFacts, StimulusController, camelize, pluralize, singularize},
    property_catalog::{self as catalog, Def, Kind},
    ruby_calls_editor::split_argument_ranges,
    ruby_code_dialog::RubyCodeDialog,
    schema_editor::unquote,
    settings_layout::redraw_on_edit,
    validation_dialog::{ValidationDialog, ruby_string},
};

// The view, as Herb reads it

/// A part of the view: an element, text, or an ERB tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) kind: NodeKind,
    /// Where it is in the view.
    pub(crate) range: Range<usize>,
    /// Where its content is, between its opening and closing tags, or `None`
    /// when it can't hold other nodes, as a void element can't.
    pub(crate) inner: Option<Range<usize>>,
    pub(crate) children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NodeKind {
    Element {
        tag: String,
        attributes: Vec<Attribute>,
        /// Where its opening tag ends, after its `>`.
        open_tag_end: usize,
    },
    /// Text, with its runs of whitespace as single spaces.
    Text(String),
    /// `<%= … %>`
    Output(Ruby),
    /// `<% … %>`
    Code(Ruby),
    /// `<%# … %>`, `<!-- … -->` or `<!DOCTYPE …>`, as written.
    Comment(String),
    /// An ERB tag with a body up to its `<% end %>`, such as `<% if … %>` or
    /// `<%= form_with … do |form| %>`.
    Block { ruby: Ruby, output: bool },
    /// A clause of a block, such as `<% else %>`, with the nodes up to the
    /// next clause or the block's end.
    Branch(Ruby),
}

/// The Ruby of an ERB tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ruby {
    /// The code between the tag's delimiters, trimmed.
    pub(crate) code: String,
    /// Where `code` is in the view.
    pub(crate) range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attribute {
    pub(crate) name: String,
    /// What's between its quotes, as written, or `None` when it has no value,
    /// as `required` has none.
    pub(crate) value: Option<String>,
    pub(crate) range: Range<usize>,
}

impl Node {
    /// Whether the Structure view lists it: all but blank text.
    pub(crate) fn is_listed(&self) -> bool {
        !matches!(&self.kind, NodeKind::Text(text) if text.trim().is_empty())
    }

    /// The element's tag in lowercase, for an element.
    pub(crate) fn tag(&self) -> Option<String> {
        match &self.kind {
            NodeKind::Element { tag, .. } => Some(tag.to_ascii_lowercase()),
            _ => None,
        }
    }

    pub(crate) fn attribute(&self, name: &str) -> Option<&Attribute> {
        match &self.kind {
            NodeKind::Element { attributes, .. } => attributes
                .iter()
                .find(|attribute| attribute.name.eq_ignore_ascii_case(name)),
            _ => None,
        }
    }

    pub(crate) fn ruby(&self) -> Option<&Ruby> {
        match &self.kind {
            NodeKind::Output(ruby) | NodeKind::Code(ruby) | NodeKind::Branch(ruby) => Some(ruby),
            NodeKind::Block { ruby, .. } => Some(ruby),
            _ => None,
        }
    }

    /// The helper the node's Ruby calls, such as `link_to`, for an ERB tag.
    pub(crate) fn helper(&self) -> Option<HelperCall> {
        helper_call(self.ruby()?)
    }

    /// Whether it can be moved, duplicated and deleted by itself: anything
    /// but a block's clause, which belongs to its block.
    pub(crate) fn stands_alone(&self) -> bool {
        !matches!(self.kind, NodeKind::Branch(_))
    }
}

/// The nodes of the view `text`, or why Herb can't read it.
pub(crate) fn parse_view(text: &str) -> Result<Vec<Node>, String> {
    let result = herb::parse(text)?;
    if let Some(error) = result.recursive_errors().first() {
        return Err(format!(
            "{} (line {})",
            error.message(),
            error.location().start.line
        ));
    }
    Ok(Converter::new(text).nodes(&result.value.children))
}

/// The line, counted from 1, that an error of [`parse_view`] names.
fn error_line(error: &str) -> Option<u32> {
    error
        .rsplit_once("(line ")?
        .1
        .strip_suffix(')')?
        .parse()
        .ok()
}

/// The node starting at `start`, among `nodes` and their descendants.
pub(crate) fn node_at(nodes: &[Node], start: usize) -> Option<&Node> {
    ancestry(nodes, start).last().copied()
}

/// The node starting at `start` and the nodes it is in, outermost first.
pub(crate) fn ancestry(nodes: &[Node], start: usize) -> Vec<&Node> {
    let mut path = Vec::new();
    let mut level = nodes;
    while let Some(node) = level
        .iter()
        .find(|node| node.range.start <= start && start < node.range.end.max(node.range.start + 1))
    {
        path.push(node);
        if node.range.start == start
            && !node.children.iter().any(|child| child.range.start == start)
        {
            return path;
        }
        level = &node.children;
    }
    Vec::new()
}

/// Turns Herb's tree into [`Node`]s, with Herb's lines and columns as
/// offsets in the view.
struct Converter<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> Converter<'a> {
    fn new(text: &'a str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        Self { text, line_starts }
    }

    /// Where a position Herb gives is in the text. Herb counts lines from
    /// one and columns in characters from zero.
    fn offset(&self, position: herb::Position) -> usize {
        let Some(line_start) = (position.line as usize)
            .checked_sub(1)
            .and_then(|line| self.line_starts.get(line))
        else {
            return self.text.len();
        };
        let line = &self.text[*line_start..];
        line.char_indices()
            .nth(position.column as usize)
            .map_or(self.text.len(), |(index, _)| line_start + index)
    }

    fn range(&self, location: &Location) -> Range<usize> {
        self.offset(location.start)..self.offset(location.end)
    }

    fn source(&self, location: &Location) -> String {
        self.text
            .get(self.range(location))
            .unwrap_or_default()
            .to_string()
    }

    fn nodes(&self, nodes: &[AnyNode]) -> Vec<Node> {
        nodes.iter().filter_map(|node| self.node(node)).collect()
    }

    fn node(&self, node: &AnyNode) -> Option<Node> {
        match node {
            AnyNode::HTMLElementNode(element) => Some(self.element(element)),
            AnyNode::HTMLTextNode(text) => self.text_node(&text.location),
            AnyNode::LiteralNode(literal) => self.text_node(&literal.location),
            AnyNode::WhitespaceNode(_) => None,
            AnyNode::ERBContentNode(erb) => Some(self.erb_tag(
                &erb.tag_opening,
                &erb.content,
                &erb.tag_closing,
                &erb.location,
            )),
            AnyNode::ERBYieldNode(erb) => Some(self.erb_tag(
                &erb.tag_opening,
                &erb.content,
                &erb.tag_closing,
                &erb.location,
            )),
            AnyNode::ERBRenderNode(erb) if erb.end_node.is_none() => Some(self.erb_tag(
                &erb.tag_opening,
                &erb.content,
                &erb.tag_closing,
                &erb.location,
            )),
            AnyNode::ERBRenderNode(erb) => {
                let mut clauses = self.rescue_clauses(erb.rescue_clause.as_deref());
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                clauses.extend(erb.ensure_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                Some(self.block(
                    &erb.location,
                    Clause::new(&erb.tag_opening, &erb.content, &erb.tag_closing, &erb.body),
                    clauses,
                    erb.end_node.as_deref(),
                ))
            }
            AnyNode::ERBIfNode(erb) => {
                let mut clauses = Vec::new();
                let mut subsequent = erb.subsequent.as_ref();
                while let Some(next) = subsequent {
                    match next {
                        ERBElseNodeOrERBIfNode::ERBIfNode(elsif) => {
                            clauses.push(Clause::new(
                                &elsif.tag_opening,
                                &elsif.content,
                                &elsif.tag_closing,
                                &elsif.statements,
                            ));
                            subsequent = elsif.subsequent.as_ref();
                        }
                        ERBElseNodeOrERBIfNode::ERBElseNode(clause) => {
                            clauses.push(Clause::new(
                                &clause.tag_opening,
                                &clause.content,
                                &clause.tag_closing,
                                &clause.statements,
                            ));
                            subsequent = None;
                        }
                    }
                }
                Some(self.block(
                    &erb.location,
                    Clause::new(
                        &erb.tag_opening,
                        &erb.content,
                        &erb.tag_closing,
                        &erb.statements,
                    ),
                    clauses,
                    erb.end_node.as_deref(),
                ))
            }
            AnyNode::ERBUnlessNode(erb) => Some(
                self.block(
                    &erb.location,
                    Clause::new(
                        &erb.tag_opening,
                        &erb.content,
                        &erb.tag_closing,
                        &erb.statements,
                    ),
                    erb.else_clause
                        .as_deref()
                        .map(|clause| {
                            Clause::new(
                                &clause.tag_opening,
                                &clause.content,
                                &clause.tag_closing,
                                &clause.statements,
                            )
                        })
                        .into_iter()
                        .collect(),
                    erb.end_node.as_deref(),
                ),
            ),
            AnyNode::ERBBlockNode(erb) => {
                let mut clauses = self.rescue_clauses(erb.rescue_clause.as_deref());
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                clauses.extend(erb.ensure_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                Some(self.block(
                    &erb.location,
                    Clause::new(&erb.tag_opening, &erb.content, &erb.tag_closing, &erb.body),
                    clauses,
                    erb.end_node.as_deref(),
                ))
            }
            AnyNode::ERBIterationBlockNode(erb) => {
                let mut clauses = self.rescue_clauses(erb.rescue_clause.as_deref());
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                clauses.extend(erb.ensure_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                Some(self.block(
                    &erb.location,
                    Clause::new(&erb.tag_opening, &erb.content, &erb.tag_closing, &erb.body),
                    clauses,
                    erb.end_node.as_deref(),
                ))
            }
            AnyNode::ERBBeginNode(erb) => {
                let mut clauses = self.rescue_clauses(erb.rescue_clause.as_deref());
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                clauses.extend(erb.ensure_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                Some(self.block(
                    &erb.location,
                    Clause::new(
                        &erb.tag_opening,
                        &erb.content,
                        &erb.tag_closing,
                        &erb.statements,
                    ),
                    clauses,
                    erb.end_node.as_deref(),
                ))
            }
            AnyNode::ERBWhileNode(erb) => Some(self.block(
                &erb.location,
                Clause::new(
                    &erb.tag_opening,
                    &erb.content,
                    &erb.tag_closing,
                    &erb.statements,
                ),
                Vec::new(),
                erb.end_node.as_deref(),
            )),
            AnyNode::ERBUntilNode(erb) => Some(self.block(
                &erb.location,
                Clause::new(
                    &erb.tag_opening,
                    &erb.content,
                    &erb.tag_closing,
                    &erb.statements,
                ),
                Vec::new(),
                erb.end_node.as_deref(),
            )),
            AnyNode::ERBForNode(erb) => Some(self.block(
                &erb.location,
                Clause::new(
                    &erb.tag_opening,
                    &erb.content,
                    &erb.tag_closing,
                    &erb.statements,
                ),
                Vec::new(),
                erb.end_node.as_deref(),
            )),
            AnyNode::ERBCaseNode(erb) => {
                let mut clauses = erb
                    .conditions
                    .iter()
                    .filter_map(|condition| match condition {
                        AnyNode::ERBWhenNode(when) => Some(Clause::new(
                            &when.tag_opening,
                            &when.content,
                            &when.tag_closing,
                            &when.statements,
                        )),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                let mut node = self.block(
                    &erb.location,
                    Clause::new(
                        &erb.tag_opening,
                        &erb.content,
                        &erb.tag_closing,
                        &erb.children,
                    ),
                    clauses,
                    erb.end_node.as_deref(),
                );
                // What goes in a case is a `when`, not a node.
                node.inner = None;
                Some(node)
            }
            AnyNode::ERBCaseMatchNode(erb) => {
                let mut clauses = erb
                    .conditions
                    .iter()
                    .filter_map(|condition| match condition {
                        AnyNode::ERBInNode(clause) => Some(Clause::new(
                            &clause.tag_opening,
                            &clause.content,
                            &clause.tag_closing,
                            &clause.statements,
                        )),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                clauses.extend(erb.else_clause.as_deref().map(|clause| {
                    Clause::new(
                        &clause.tag_opening,
                        &clause.content,
                        &clause.tag_closing,
                        &clause.statements,
                    )
                }));
                let mut node = self.block(
                    &erb.location,
                    Clause::new(
                        &erb.tag_opening,
                        &erb.content,
                        &erb.tag_closing,
                        &erb.children,
                    ),
                    clauses,
                    erb.end_node.as_deref(),
                );
                node.inner = None;
                Some(node)
            }
            other => {
                let location = other.location();
                let range = self.range(location);
                if range.is_empty() {
                    return None;
                }
                Some(Node {
                    kind: NodeKind::Comment(self.source(location)),
                    range,
                    inner: None,
                    children: Vec::new(),
                })
            }
        }
    }

    fn rescue_clauses<'b>(
        &self,
        mut rescue: Option<&'b herb::nodes::ERBRescueNode>,
    ) -> Vec<Clause<'b>> {
        let mut clauses = Vec::new();
        while let Some(clause) = rescue {
            clauses.push(Clause::new(
                &clause.tag_opening,
                &clause.content,
                &clause.tag_closing,
                &clause.statements,
            ));
            rescue = clause.subsequent.as_deref();
        }
        clauses
    }

    fn text_node(&self, location: &Location) -> Option<Node> {
        let range = self.range(location);
        let source = self.text.get(range.clone())?;
        let trimmed = source.trim();
        if trimmed.is_empty() {
            return None;
        }
        let start = range.start + (source.len() - source.trim_start().len());
        Some(Node {
            kind: NodeKind::Text(trimmed.split_whitespace().collect::<Vec<_>>().join(" ")),
            range: start..start + trimmed.len(),
            inner: None,
            children: Vec::new(),
        })
    }

    fn token_range(&self, token: &Option<Token>) -> Option<Range<usize>> {
        token.as_ref().map(|token| self.range(&token.location))
    }

    /// The trimmed Ruby of an ERB tag, from its content token.
    fn ruby(&self, content: &Option<Token>, fallback: usize) -> Ruby {
        let range = self.token_range(content).unwrap_or(fallback..fallback);
        let source = self.text.get(range.clone()).unwrap_or_default();
        let start = range.start + (source.len() - source.trim_start().len());
        let code = source.trim().to_string();
        Ruby {
            range: start..start + code.len(),
            code,
        }
    }

    fn erb_tag(
        &self,
        opening: &Option<Token>,
        content: &Option<Token>,
        closing: &Option<Token>,
        location: &Location,
    ) -> Node {
        let range = self.range(location);
        let opening = opening
            .as_ref()
            .map(|token| token.value.as_str())
            .unwrap_or("<%");
        let kind = if opening.starts_with("<%#") {
            NodeKind::Comment(self.source(location))
        } else {
            let mut ruby = self.ruby(content, range.start);
            if ruby.range.start == range.start {
                // Without a content token, the code is what's between the
                // delimiters.
                let end = self
                    .token_range(closing)
                    .map_or(range.end, |closing| closing.start);
                let start = (range.start + opening.len()).min(end);
                let source = self.text.get(start..end).unwrap_or_default();
                let leading = source.len() - source.trim_start().len();
                ruby = Ruby {
                    code: source.trim().to_string(),
                    range: start + leading..start + leading + source.trim().len(),
                };
            }
            if opening.starts_with("<%=") {
                NodeKind::Output(ruby)
            } else {
                NodeKind::Code(ruby)
            }
        };
        Node {
            kind,
            range,
            inner: None,
            children: Vec::new(),
        }
    }

    fn block(
        &self,
        location: &Location,
        head: Clause,
        mut clauses: Vec<Clause>,
        end: Option<&ERBEndNode>,
    ) -> Node {
        let range = self.range(location);
        let end_start = end.map_or(range.end, |end| self.range(&end.location).start);
        let head_end = self
            .token_range(head.closing)
            .map_or(range.start, |closing| closing.end);
        clauses.sort_by_key(|clause| self.token_range(clause.opening).map(|range| range.start));
        let clause_starts = clauses
            .iter()
            .map(|clause| {
                self.token_range(clause.opening)
                    .map_or(end_start, |range| range.start)
            })
            .collect::<Vec<_>>();
        let mut children = self.nodes(head.statements);
        for (index, clause) in clauses.iter().enumerate() {
            let start = clause_starts.get(index).copied().unwrap_or(end_start);
            let branch_end = clause_starts.get(index + 1).copied().unwrap_or(end_start);
            let tag_end = self
                .token_range(clause.closing)
                .map_or(start, |closing| closing.end);
            children.push(Node {
                kind: NodeKind::Branch(self.ruby(clause.content, start)),
                range: start..branch_end,
                inner: Some(tag_end.min(branch_end)..branch_end),
                children: self.nodes(clause.statements),
            });
        }
        let inner_end = clause_starts.first().copied().unwrap_or(end_start);
        let opening = head
            .opening
            .as_ref()
            .map(|token| token.value.as_str())
            .unwrap_or("<%");
        Node {
            kind: NodeKind::Block {
                ruby: self.ruby(head.content, range.start),
                output: opening.starts_with("<%="),
            },
            range,
            inner: Some(head_end.min(inner_end)..inner_end),
            children,
        }
    }

    fn element(&self, element: &HTMLElementNode) -> Node {
        let range = self.range(&element.location);
        let mut tag = element
            .tag_name
            .as_ref()
            .map(|token| token.value.clone())
            .unwrap_or_default();
        let mut attributes = Vec::new();
        let mut open_tag_end = range.start;
        if let Some(open_tag) = &element.open_tag {
            let location = match open_tag {
                ERBOpenTagNodeOrHTMLConditionalOpenTagNodeOrHTMLOpenTagNode::HTMLOpenTagNode(open) => {
                    attributes = open
                        .children
                        .iter()
                        .filter_map(|child| match child {
                            AnyNode::HTMLAttributeNode(attribute) => {
                                Some(self.attribute(attribute))
                            }
                            _ => None,
                        })
                        .collect();
                    if tag.is_empty()
                        && let Some(name) = &open.tag_name
                    {
                        tag = name.value.clone();
                    }
                    &open.location
                }
                ERBOpenTagNodeOrHTMLConditionalOpenTagNodeOrHTMLOpenTagNode::HTMLConditionalOpenTagNode(open) => {
                    &open.location
                }
                ERBOpenTagNodeOrHTMLConditionalOpenTagNodeOrHTMLOpenTagNode::ERBOpenTagNode(open) => {
                    &open.location
                }
            };
            open_tag_end = self.range(location).end;
        }
        let inner = if element.is_void {
            None
        } else {
            let inner_end = match &element.close_tag {
                Some(ERBEndNodeOrHTMLCloseTagNodeOrHTMLOmittedCloseTagNodeOrHTMLVirtualCloseTagNode::HTMLCloseTagNode(close)) => {
                    self.range(&close.location).start
                }
                Some(ERBEndNodeOrHTMLCloseTagNodeOrHTMLOmittedCloseTagNodeOrHTMLVirtualCloseTagNode::ERBEndNode(close)) => {
                    self.range(&close.location).start
                }
                _ => range.end,
            };
            Some(open_tag_end.min(inner_end)..inner_end)
        };
        Node {
            kind: NodeKind::Element {
                tag,
                attributes,
                open_tag_end,
            },
            range,
            inner,
            children: self.nodes(&element.body),
        }
    }

    fn attribute(&self, attribute: &herb::nodes::HTMLAttributeNode) -> Attribute {
        let name = attribute
            .name
            .as_ref()
            .map(|name| self.source(&name.location))
            .unwrap_or_default();
        let value =
            attribute
                .value
                .as_ref()
                .map(|value| match (&value.open_quote, &value.close_quote) {
                    (Some(open), Some(close)) if value.quoted => {
                        let start = self.range(&open.location).end;
                        let end = self.range(&close.location).start;
                        self.text.get(start..end).unwrap_or_default().to_string()
                    }
                    _ => self.source(&value.location),
                });
        Attribute {
            name,
            value,
            range: self.range(&attribute.location),
        }
    }
}

/// An ERB tag that opens a block or one of its clauses, with the nodes up to
/// the next.
struct Clause<'a> {
    opening: &'a Option<Token>,
    content: &'a Option<Token>,
    closing: &'a Option<Token>,
    statements: &'a [AnyNode],
}

impl<'a> Clause<'a> {
    fn new(
        opening: &'a Option<Token>,
        content: &'a Option<Token>,
        closing: &'a Option<Token>,
        statements: &'a [AnyNode],
    ) -> Self {
        Self {
            opening,
            content,
            closing,
            statements,
        }
    }
}

// Rails helpers

/// A call of a helper, such as `link_to "Home", root_path, class: "nav"` or
/// `form.text_field :name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HelperCall {
    /// What it's called on, such as the form builder `form`.
    pub(crate) receiver: Option<String>,
    pub(crate) name: String,
    pub(crate) arguments: Vec<Argument>,
    /// Where the name ends in the view.
    pub(crate) name_end: usize,
    /// Where a new last argument goes in the view.
    pub(crate) append_at: usize,
    pub(crate) parenthesized: bool,
    /// The block's variable, `form` for `do |form|`.
    pub(crate) block_variable: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Argument {
    /// Its key, for a keyword argument such as `class: "nav"`.
    pub(crate) key: Option<String>,
    /// Its value, without its key.
    pub(crate) value: String,
    /// Where the whole argument is in the view.
    pub(crate) range: Range<usize>,
    /// Where its value is in the view.
    pub(crate) value_range: Range<usize>,
}

impl HelperCall {
    pub(crate) fn positional(&self) -> impl Iterator<Item = &Argument> {
        self.arguments
            .iter()
            .filter(|argument| argument.key.is_none())
    }

    pub(crate) fn keyword(&self, key: &str) -> Option<&Argument> {
        self.arguments
            .iter()
            .find(|argument| argument.key.as_deref() == Some(key))
    }

    /// The `index`th positional argument as text, when it's a string literal.
    pub(crate) fn string(&self, index: usize) -> Option<String> {
        unquote(&self.positional().nth(index)?.value)
    }

    /// The `index`th positional argument as written.
    pub(crate) fn positional_code(&self, index: usize) -> Option<&str> {
        Some(self.positional().nth(index)?.value.as_str())
    }

    pub(crate) fn spec(&self) -> Option<&'static HelperSpec> {
        HELPERS
            .iter()
            .find(|spec| spec.name == self.name && spec.form_builder == self.receiver.is_some())
    }
}

fn identifier_end(code: &str, start: usize) -> Option<usize> {
    let rest = code.get(start..)?;
    let mut characters = rest.char_indices();
    let (_, first) = characters.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut end = rest.len();
    for (index, character) in characters {
        if character == '?' || character == '!' {
            end = index + 1;
            break;
        }
        if !(character.is_ascii_alphanumeric() || character == '_') {
            end = index;
            break;
        }
    }
    Some(start + end)
}

/// The helper `ruby` calls, when it's a call of a method by name with
/// arguments, as `link_to "Home", root_path` is.
pub(crate) fn helper_call(ruby: &Ruby) -> Option<HelperCall> {
    let code = ruby.code.as_str();
    let base = ruby.range.start;
    // A block's `do |form|` isn't one of the call's arguments.
    let (call, block_variable) = match code.rfind(" do") {
        Some(index)
            if code[index + 3..].trim().is_empty()
                || (code[index + 3..].trim().starts_with('|')
                    && code[index + 3..].trim().ends_with('|')) =>
        {
            let parameters = code[index + 3..].trim().trim_matches('|');
            let variable = parameters
                .split(',')
                .next()
                .map(str::trim)
                .filter(|variable| !variable.is_empty())
                .map(str::to_string);
            (&code[..index], variable)
        }
        _ => (code, None),
    };
    let mut name_start = 0;
    let mut name_end = identifier_end(call, 0)?;
    let mut receiver = None;
    if call[name_end..].starts_with('.') {
        receiver = Some(call[..name_end].to_string());
        name_start = name_end + 1;
        name_end = identifier_end(call, name_start)?;
    }
    let name = call[name_start..name_end].to_string();
    let rest = &call[name_end..];
    let (arguments_start, arguments_end, parenthesized) = if rest.starts_with('(') {
        let close = matching_parenthesis(call, name_end)?;
        if !call[close + 1..].trim().is_empty() {
            return None;
        }
        (name_end + 1, close, true)
    } else if rest.is_empty() {
        (name_end, name_end, false)
    } else if rest.starts_with(char::is_whitespace) {
        (name_end, call.len(), false)
    } else {
        return None;
    };
    let arguments_code = &call[arguments_start..arguments_end];
    let arguments = split_argument_ranges(arguments_code)
        .into_iter()
        .filter(|range| !range.is_empty())
        .map(|range| {
            let argument = &arguments_code[range.clone()];
            let start = arguments_start + range.start;
            let (key, value_offset) = argument_key(argument).unzip();
            let value_offset = value_offset.unwrap_or(0);
            Argument {
                key,
                value: argument[value_offset..].to_string(),
                range: base + start..base + start + argument.len(),
                value_range: base + start + value_offset..base + start + argument.len(),
            }
        })
        .collect::<Vec<_>>();
    let append_at = if parenthesized {
        arguments
            .last()
            .map_or(base + arguments_end, |argument| argument.range.end)
    } else {
        arguments
            .last()
            .map_or(base + name_end, |argument| argument.range.end)
    };
    Some(HelperCall {
        receiver,
        name,
        arguments,
        name_end: base + name_end,
        append_at,
        parenthesized,
        block_variable,
    })
}

/// Where the parenthesis that closes the one at `open` in `code` is.
fn matching_parenthesis(code: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in code.get(open..)?.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(open + index);
                    }
                }
                _ => {}
            },
        }
    }
    None
}

/// The key of a keyword argument, as `class` for `class: "nav"` or
/// `data-turbo` for `"data-turbo": true`, and where its value starts.
fn argument_key(argument: &str) -> Option<(String, usize)> {
    let (key, after_key) = if let Some(rest) = argument.strip_prefix('"') {
        let close = rest.find('"')?;
        (rest[..close].to_string(), close + 2)
    } else {
        let end = identifier_end(argument, 0)?;
        (argument[..end].to_string(), end)
    };
    let rest = argument.get(after_key..)?;
    let after_colon = rest.strip_prefix(':')?;
    // `Foo::Bar` and `a ? b : c` aren't keys.
    if !after_colon.starts_with(char::is_whitespace) {
        return None;
    }
    let value_start = after_key + 1 + (after_colon.len() - after_colon.trim_start().len());
    Some((key, value_start))
}

/// How the wireframe draws a helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Link,
    Button,
    TextField,
    TextArea,
    CheckBox,
    Select,
    Label,
    Image,
    Container,
    Render,
}

/// A helper the inspector and the wireframe know, with what its positional
/// arguments mean.
pub(crate) struct HelperSpec {
    pub(crate) name: &'static str,
    /// Whether it's a method of a form builder, as `form.text_field` is.
    pub(crate) form_builder: bool,
    pub(crate) arguments: &'static [&'static str],
    pub(crate) look: Look,
}

const fn helper(
    name: &'static str,
    form_builder: bool,
    arguments: &'static [&'static str],
    look: Look,
) -> HelperSpec {
    HelperSpec {
        name,
        form_builder,
        arguments,
        look,
    }
}

pub(crate) const HELPERS: &[HelperSpec] = &[
    helper("link_to", false, &["Text", "Path"], Look::Link),
    helper("mail_to", false, &["Email", "Text"], Look::Link),
    helper("button_to", false, &["Text", "Path"], Look::Button),
    helper("image_tag", false, &["Source"], Look::Image),
    helper("form_with", false, &[], Look::Container),
    helper("form_for", false, &["Record"], Look::Container),
    helper("fields_for", false, &["Record"], Look::Container),
    helper("turbo_frame_tag", false, &["Id"], Look::Container),
    helper("content_tag", false, &["Tag", "Content"], Look::Container),
    helper("render", false, &["Partial"], Look::Render),
    helper("label_tag", false, &["Name", "Text"], Look::Label),
    helper("text_field_tag", false, &["Name", "Value"], Look::TextField),
    helper(
        "email_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "password_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "number_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "search_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper("date_field_tag", false, &["Name", "Value"], Look::TextField),
    helper(
        "telephone_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper("url_field_tag", false, &["Name", "Value"], Look::TextField),
    helper("time_field_tag", false, &["Name", "Value"], Look::TextField),
    helper(
        "color_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "range_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "datetime_local_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper(
        "rich_text_area_tag",
        false,
        &["Name", "Content"],
        Look::TextArea,
    ),
    helper("file_field_tag", false, &["Name"], Look::TextField),
    helper(
        "radio_button_tag",
        false,
        &["Name", "Value"],
        Look::CheckBox,
    ),
    helper("turbo_stream_from", false, &["Streamable"], Look::Render),
    helper("content_for", false, &["Name"], Look::Container),
    helper(
        "hidden_field_tag",
        false,
        &["Name", "Value"],
        Look::TextField,
    ),
    helper("text_area_tag", false, &["Name", "Content"], Look::TextArea),
    helper("textarea_tag", false, &["Name", "Content"], Look::TextArea),
    helper("check_box_tag", false, &["Name", "Value"], Look::CheckBox),
    helper("checkbox_tag", false, &["Name", "Value"], Look::CheckBox),
    helper("select_tag", false, &["Name", "Choices"], Look::Select),
    helper("submit_tag", false, &["Text"], Look::Button),
    helper("button_tag", false, &["Text"], Look::Button),
    helper("label", true, &["Field", "Text"], Look::Label),
    helper("text_field", true, &["Field"], Look::TextField),
    helper("email_field", true, &["Field"], Look::TextField),
    helper("password_field", true, &["Field"], Look::TextField),
    helper("number_field", true, &["Field"], Look::TextField),
    helper("telephone_field", true, &["Field"], Look::TextField),
    helper("phone_field", true, &["Field"], Look::TextField),
    helper("url_field", true, &["Field"], Look::TextField),
    helper("search_field", true, &["Field"], Look::TextField),
    helper("date_field", true, &["Field"], Look::TextField),
    helper("datetime_field", true, &["Field"], Look::TextField),
    helper("datetime_local_field", true, &["Field"], Look::TextField),
    helper("time_field", true, &["Field"], Look::TextField),
    helper("color_field", true, &["Field"], Look::TextField),
    helper("range_field", true, &["Field"], Look::TextField),
    helper("file_field", true, &["Field"], Look::TextField),
    helper("hidden_field", true, &["Field"], Look::TextField),
    helper("text_area", true, &["Field"], Look::TextArea),
    helper("textarea", true, &["Field"], Look::TextArea),
    helper("rich_text_area", true, &["Field"], Look::TextArea),
    helper("rich_textarea", true, &["Field"], Look::TextArea),
    helper("check_box", true, &["Field"], Look::CheckBox),
    helper("checkbox", true, &["Field"], Look::CheckBox),
    helper("radio_button", true, &["Field", "Value"], Look::CheckBox),
    helper("select", true, &["Field", "Choices"], Look::Select),
    helper(
        "collection_select",
        true,
        &["Field", "Collection", "Value method", "Text method"],
        Look::Select,
    ),
    helper("submit", true, &["Text"], Look::Button),
    helper("button", true, &["Text"], Look::Button),
];

// Components

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// The palette's sections, in the order it shows them: what views are made
/// of most often first, and the Rails helper before the plain HTML it writes.
pub(crate) enum Section {
    Layout,
    Text,
    TextHelpers,
    LinksAndButtons,
    Logic,
    Form,
    MoreFields,
    Lists,
    Tables,
    Media,
    PartialsAndTurbo,
    /// What a layout's `<head>` holds: its title, meta tags and assets.
    Head,
    HtmlForms,
}

impl Section {
    pub(crate) const ALL: [Section; 13] = [
        Section::Layout,
        Section::Text,
        Section::TextHelpers,
        Section::LinksAndButtons,
        Section::Logic,
        Section::Form,
        Section::MoreFields,
        Section::Lists,
        Section::Tables,
        Section::Media,
        Section::PartialsAndTurbo,
        Section::Head,
        Section::HtmlForms,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Section::Layout => "Layout",
            Section::Text => "Text",
            Section::TextHelpers => "Text & Number Helpers",
            Section::LinksAndButtons => "Links & Buttons",
            Section::Logic => "Ruby Logic",
            Section::Form => "Form",
            Section::MoreFields => "More Form Fields",
            Section::Lists => "Lists",
            Section::Tables => "Tables",
            Section::Media => "Images & Media",
            Section::PartialsAndTurbo => "Partials & Turbo",
            Section::Head => "Head & Assets",
            Section::HtmlForms => "HTML Form Elements",
        }
    }
}

/// What a component's code depends on where it goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InsertContext {
    /// The variable of the form builder of the `form_with` it goes in.
    pub(crate) form: Option<String>,
    /// The instance variable a form of the view's folder is for, as `@post`
    /// in `app/views/posts`.
    pub(crate) model: Option<String>,
}

/// An item of the palette.
pub(crate) struct Component {
    pub(crate) name: &'static str,
    pub(crate) section: Section,
    pub(crate) icon: IconName,
    pub(crate) snippet: fn(&InsertContext) -> String,
}

const fn component(
    name: &'static str,
    section: Section,
    icon: IconName,
    snippet: fn(&InsertContext) -> String,
) -> Component {
    Component {
        name,
        section,
        icon,
        snippet,
    }
}

/// A form field: the form builder's method inside a form, and the `_tag`
/// helper elsewhere.
fn form_field(
    context: &InsertContext,
    method: &str,
    arguments: &str,
    tag_arguments: &str,
) -> String {
    match &context.form {
        Some(form) => format!("<%= {form}.{method} {arguments} %>"),
        None => format!("<%= {method}_tag {tag_arguments} %>"),
    }
}

/// The model of the view's folder, as `post`, and its plural, `posts`.
fn model_names(context: &InsertContext) -> (String, String) {
    let singular = context
        .model
        .as_deref()
        .map(|model| model.trim_start_matches('@').to_string())
        .unwrap_or_else(|| "item".to_string());
    let plural = crate::project_facts::pluralize(&singular);
    (singular, plural)
}

pub(crate) const COMPONENTS: &[Component] = &[
    component("div", Section::Layout, IconName::Box, |_| {
        "<div></div>".into()
    }),
    component("section", Section::Layout, IconName::Box, |_| {
        "<section></section>".into()
    }),
    component("header", Section::Layout, IconName::Box, |_| {
        "<header></header>".into()
    }),
    component("footer", Section::Layout, IconName::Box, |_| {
        "<footer></footer>".into()
    }),
    component("nav", Section::Layout, IconName::Menu, |_| {
        "<nav></nav>".into()
    }),
    component("main", Section::Layout, IconName::Box, |_| {
        "<main></main>".into()
    }),
    component("article", Section::Layout, IconName::Box, |_| {
        "<article></article>".into()
    }),
    component("aside", Section::Layout, IconName::Box, |_| {
        "<aside></aside>".into()
    }),
    component("details", Section::Layout, IconName::ChevronDown, |_| {
        "<details>\n  <summary>Summary</summary>\n</details>".into()
    }),
    component("dialog", Section::Layout, IconName::Maximize, |_| {
        "<dialog></dialog>".into()
    }),
    component("content_tag", Section::Layout, IconName::Box, |_| {
        "<%= content_tag :div do %>\n<% end %>".into()
    }),
    component("tag", Section::Layout, IconName::Box, |_| {
        "<%= tag.div do %>\n<% end %>".into()
    }),
    component("address", Section::Layout, IconName::Box, |_| {
        "<address></address>".into()
    }),
    component("hgroup", Section::Layout, IconName::FontSize, |_| {
        "<hgroup>\n  <h1>Heading</h1>\n  <p>Subheading</p>\n</hgroup>".into()
    }),
    component("search", Section::Layout, IconName::MagnifyingGlass, |_| {
        "<search></search>".into()
    }),
    component("h1", Section::Text, IconName::FontSize, |_| {
        "<h1>Heading</h1>".into()
    }),
    component("h2", Section::Text, IconName::FontSize, |_| {
        "<h2>Heading</h2>".into()
    }),
    component("h3", Section::Text, IconName::FontSize, |_| {
        "<h3>Heading</h3>".into()
    }),
    component("p", Section::Text, IconName::Font, |_| "<p>Text</p>".into()),
    component("span", Section::Text, IconName::Font, |_| {
        "<span>Text</span>".into()
    }),
    component("strong", Section::Text, IconName::Font, |_| {
        "<strong>Text</strong>".into()
    }),
    component("em", Section::Text, IconName::Font, |_| {
        "<em>Text</em>".into()
    }),
    component("small", Section::Text, IconName::Font, |_| {
        "<small>Text</small>".into()
    }),
    component("blockquote", Section::Text, IconName::Quote, |_| {
        "<blockquote>Quote</blockquote>".into()
    }),
    component("code", Section::Text, IconName::Code, |_| {
        "<code>code</code>".into()
    }),
    component("pre", Section::Text, IconName::Code, |_| {
        "<pre><code>Code</code></pre>".into()
    }),
    component("hr", Section::Text, IconName::Dash, |_| "<hr>".into()),
    component("br", Section::Text, IconName::Return, |_| "<br>".into()),
    component("h4", Section::Text, IconName::FontSize, |_| {
        "<h4>Heading</h4>".into()
    }),
    component("h5", Section::Text, IconName::FontSize, |_| {
        "<h5>Heading</h5>".into()
    }),
    component("h6", Section::Text, IconName::FontSize, |_| {
        "<h6>Heading</h6>".into()
    }),
    component("b", Section::Text, IconName::FontWeight, |_| {
        "<b>Text</b>".into()
    }),
    component("i", Section::Text, IconName::Font, |_| "<i>Text</i>".into()),
    component("u", Section::Text, IconName::Font, |_| "<u>Text</u>".into()),
    component("s", Section::Text, IconName::Font, |_| "<s>Text</s>".into()),
    component("mark", Section::Text, IconName::Font, |_| {
        "<mark>Text</mark>".into()
    }),
    component("abbr", Section::Text, IconName::Font, |_| {
        "<abbr title=\"\">Abbr</abbr>".into()
    }),
    component("cite", Section::Text, IconName::Quote, |_| {
        "<cite>Title</cite>".into()
    }),
    component("q", Section::Text, IconName::Quote, |_| {
        "<q>Quote</q>".into()
    }),
    component("time", Section::Text, IconName::Clock, |_| {
        "<time datetime=\"\">Time</time>".into()
    }),
    component("kbd", Section::Text, IconName::Keyboard, |_| {
        "<kbd>Key</kbd>".into()
    }),
    component("samp", Section::Text, IconName::Code, |_| {
        "<samp>Output</samp>".into()
    }),
    component("var", Section::Text, IconName::Code, |_| {
        "<var>x</var>".into()
    }),
    component("sub", Section::Text, IconName::Font, |_| {
        "<sub>Text</sub>".into()
    }),
    component("sup", Section::Text, IconName::Font, |_| {
        "<sup>Text</sup>".into()
    }),
    component("del", Section::Text, IconName::Font, |_| {
        "<del>Text</del>".into()
    }),
    component("ins", Section::Text, IconName::Font, |_| {
        "<ins>Text</ins>".into()
    }),
    component("dfn", Section::Text, IconName::Font, |_| {
        "<dfn>Term</dfn>".into()
    }),
    component("wbr", Section::Text, IconName::Return, |_| "<wbr>".into()),
    // Text & Number Helpers: what Rails' view helpers write from values.
    component("t", Section::TextHelpers, IconName::Public, |_| {
        "<%= t \".title\" %>".into()
    }),
    component("l", Section::TextHelpers, IconName::Clock, |context| {
        let (singular, _) = model_names(context);
        format!("<%= l @{singular}.created_at, format: :short %>")
    }),
    component("time_tag", Section::TextHelpers, IconName::Clock, |_| {
        "<%= time_tag Time.current %>".into()
    }),
    component(
        "time_ago_in_words",
        Section::TextHelpers,
        IconName::Clock,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= time_ago_in_words @{singular}.created_at %> ago")
        },
    ),
    component(
        "simple_format",
        Section::TextHelpers,
        IconName::TextWrap,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= simple_format @{singular}.body %>")
        },
    ),
    component(
        "truncate",
        Section::TextHelpers,
        IconName::Scissors,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= truncate @{singular}.name, length: 30 %>")
        },
    ),
    component(
        "pluralize",
        Section::TextHelpers,
        IconName::Font,
        |context| {
            let (singular, plural) = model_names(context);
            format!("<%= pluralize @{plural}.size, \"{singular}\" %>")
        },
    ),
    component(
        "sanitize",
        Section::TextHelpers,
        IconName::Eraser,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= sanitize @{singular}.body %>")
        },
    ),
    component(
        "number_to_currency",
        Section::TextHelpers,
        IconName::Hash,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= number_to_currency @{singular}.price %>")
        },
    ),
    component(
        "number_to_percentage",
        Section::TextHelpers,
        IconName::Hash,
        |_| "<%= number_to_percentage 50, precision: 0 %>".into(),
    ),
    component(
        "number_with_delimiter",
        Section::TextHelpers,
        IconName::Hash,
        |_| "<%= number_with_delimiter 1234567 %>".into(),
    ),
    component(
        "number_to_human_size",
        Section::TextHelpers,
        IconName::Hash,
        |_| "<%= number_to_human_size 1024 %>".into(),
    ),
    component(
        "number_to_phone",
        Section::TextHelpers,
        IconName::Hash,
        |_| "<%= number_to_phone 5550100 %>".into(),
    ),
    component("link_to", Section::LinksAndButtons, IconName::Link, |_| {
        "<%= link_to \"Link\", root_path %>".into()
    }),
    component(
        "button_to",
        Section::LinksAndButtons,
        IconName::SquareDot,
        |_| "<%= button_to \"Button\", root_path %>".into(),
    ),
    component(
        "mail_to",
        Section::LinksAndButtons,
        IconName::Envelope,
        |_| "<%= mail_to \"name@example.com\" %>".into(),
    ),
    component("a", Section::LinksAndButtons, IconName::Link, |_| {
        "<a href=\"#\">Link</a>".into()
    }),
    component(
        "button",
        Section::LinksAndButtons,
        IconName::SquareDot,
        |_| "<button type=\"button\">Button</button>".into(),
    ),
    component(
        "link_to do",
        Section::LinksAndButtons,
        IconName::Link,
        |_| "<%= link_to root_path do %>\n<% end %>".into(),
    ),
    component(
        "link_to_if",
        Section::LinksAndButtons,
        IconName::Link,
        |_| "<%= link_to_if condition, \"Link\", root_path %>".into(),
    ),
    component(
        "link_to_unless_current",
        Section::LinksAndButtons,
        IconName::Link,
        |_| "<%= link_to_unless_current \"Home\", root_path %>".into(),
    ),
    component(
        "phone_to",
        Section::LinksAndButtons,
        IconName::OnCall,
        |_| "<%= phone_to \"+1 555 0100\" %>".into(),
    ),
    component("sms_to", Section::LinksAndButtons, IconName::Chat, |_| {
        "<%= sms_to \"+1 555 0100\" %>".into()
    }),
    component("if", Section::Logic, IconName::Split, |_| {
        "<% if condition %>\n<% end %>".into()
    }),
    component("if else", Section::Logic, IconName::Split, |_| {
        "<% if condition %>\n<% else %>\n<% end %>".into()
    }),
    component("if elsif", Section::Logic, IconName::Split, |_| {
        "<% if condition %>\n<% elsif other_condition %>\n<% else %>\n<% end %>".into()
    }),
    component("unless", Section::Logic, IconName::Split, |_| {
        "<% unless condition %>\n<% end %>".into()
    }),
    component("case", Section::Logic, IconName::Split, |_| {
        "<% case value %>\n<% when :first %>\n<% else %>\n<% end %>".into()
    }),
    component("each", Section::Logic, IconName::ArrowCircle, |context| {
        let (singular, plural) = model_names(context);
        format!("<% @{plural}.each do |{singular}| %>\n<% end %>")
    }),
    component(
        "each_with_index",
        Section::Logic,
        IconName::ArrowCircle,
        |context| {
            let (singular, plural) = model_names(context);
            format!("<% @{plural}.each_with_index do |{singular}, index| %>\n<% end %>")
        },
    ),
    component("times", Section::Logic, IconName::ArrowCircle, |_| {
        "<% 3.times do |index| %>\n<% end %>".into()
    }),
    component("output", Section::Logic, IconName::Code, |context| {
        let (singular, _) = model_names(context);
        format!("<%= @{singular}.name %>")
    }),
    component("comment", Section::Logic, IconName::Hash, |_| {
        "<%# Comment %>".into()
    }),
    // Form: the form and the fields most forms have.
    component("form_with", Section::Form, IconName::Notepad, |context| {
        let target = match &context.model {
            Some(model) => format!("model: {model}"),
            None => "url: root_path".to_string(),
        };
        format!("<%= form_with {target} do |form| %>\n<% end %>")
    }),
    component("label", Section::Form, IconName::Font, |context| {
        form_field(context, "label", ":name", ":name")
    }),
    component(
        "text_field",
        Section::Form,
        IconName::CursorIBeam,
        |context| form_field(context, "text_field", ":name", ":name"),
    ),
    component("text_area", Section::Form, IconName::Notepad, |context| {
        form_field(context, "text_area", ":body", ":body")
    }),
    component(
        "email_field",
        Section::Form,
        IconName::Envelope,
        |context| form_field(context, "email_field", ":email", ":email"),
    ),
    component("password_field", Section::Form, IconName::Lock, |context| {
        form_field(context, "password_field", ":password", ":password")
    }),
    component("select", Section::Form, IconName::ChevronDown, |context| {
        form_field(
            context,
            "select",
            ":category, []",
            ":category, options_for_select([])",
        )
    }),
    component("check_box", Section::Form, IconName::Check, |context| {
        form_field(context, "check_box", ":accepted", ":accepted")
    }),
    component("radio_button", Section::Form, IconName::Circle, |context| {
        form_field(
            context,
            "radio_button",
            ":size, \"small\"",
            ":size, \"small\"",
        )
    }),
    component(
        "submit",
        Section::Form,
        IconName::SquareDot,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.submit %>"),
            None => "<%= submit_tag \"Save\" %>".to_string(),
        },
    ),
    component(
        "number_field",
        Section::MoreFields,
        IconName::Hash,
        |context| form_field(context, "number_field", ":quantity", ":quantity"),
    ),
    component(
        "date_field",
        Section::MoreFields,
        IconName::Clock,
        |context| form_field(context, "date_field", ":date", ":date"),
    ),
    component(
        "datetime_field",
        Section::MoreFields,
        IconName::Clock,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.datetime_field :starts_at %>"),
            None => "<%= datetime_local_field_tag :starts_at %>".to_string(),
        },
    ),
    component(
        "time_field",
        Section::MoreFields,
        IconName::Clock,
        |context| form_field(context, "time_field", ":time", ":time"),
    ),
    component(
        "collection_select",
        Section::MoreFields,
        IconName::ChevronDown,
        |context| {
            match &context.form {
            Some(form) => format!(
                "<%= {form}.collection_select :category_id, Category.all, :id, :name %>"
            ),
            None => "<%= select_tag :category_id, options_from_collection_for_select(Category.all, :id, :name) %>".to_string(),
        }
        },
    ),
    component(
        "rich_text_area",
        Section::MoreFields,
        IconName::Notepad,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.rich_text_area :content %>"),
            None => "<%= rich_text_area_tag :content %>".to_string(),
        },
    ),
    component(
        "file_field",
        Section::MoreFields,
        IconName::Paperclip,
        |context| form_field(context, "file_field", ":attachment", ":attachment"),
    ),
    component(
        "hidden_field",
        Section::MoreFields,
        IconName::EyeOff,
        |context| form_field(context, "hidden_field", ":id", ":id"),
    ),
    component(
        "telephone_field",
        Section::MoreFields,
        IconName::CursorIBeam,
        |context| form_field(context, "telephone_field", ":phone", ":phone"),
    ),
    component(
        "url_field",
        Section::MoreFields,
        IconName::Link,
        |context| form_field(context, "url_field", ":website", ":website"),
    ),
    component(
        "search_field",
        Section::MoreFields,
        IconName::MagnifyingGlass,
        |context| form_field(context, "search_field", ":query", ":query"),
    ),
    component(
        "color_field",
        Section::MoreFields,
        IconName::Circle,
        |context| form_field(context, "color_field", ":color", ":color"),
    ),
    component(
        "range_field",
        Section::MoreFields,
        IconName::Dash,
        |context| form_field(context, "range_field", ":level", ":level"),
    ),
    component(
        "fields_for",
        Section::MoreFields,
        IconName::Notepad,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.fields_for :items do |item_form| %>\n<% end %>"),
            None => "<%= fields_for :item do |item_form| %>\n<% end %>".to_string(),
        },
    ),
    component(
        "button",
        Section::MoreFields,
        IconName::SquareDot,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.button \"Save\" %>"),
            None => "<%= button_tag \"Save\" %>".to_string(),
        },
    ),
    component(
        "month_field",
        Section::MoreFields,
        IconName::Clock,
        |context| form_field(context, "month_field", ":month", ":month"),
    ),
    component(
        "week_field",
        Section::MoreFields,
        IconName::Clock,
        |context| form_field(context, "week_field", ":week", ":week"),
    ),
    component(
        "date_select",
        Section::MoreFields,
        IconName::Clock,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.date_select :date %>"),
            None => "<%= select_date %>".to_string(),
        },
    ),
    component(
        "time_select",
        Section::MoreFields,
        IconName::Clock,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.time_select :time %>"),
            None => "<%= select_time %>".to_string(),
        },
    ),
    component(
        "datetime_select",
        Section::MoreFields,
        IconName::Clock,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.datetime_select :starts_at %>"),
            None => "<%= select_datetime %>".to_string(),
        },
    ),
    component(
        "time_zone_select",
        Section::MoreFields,
        IconName::Public,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.time_zone_select :time_zone %>"),
            None => "<%= select_tag :time_zone, time_zone_options_for_select %>".to_string(),
        },
    ),
    component(
        "weekday_select",
        Section::MoreFields,
        IconName::ChevronDown,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.weekday_select :weekday %>"),
            None => "<%= select_tag :weekday, weekday_options_for_select %>".to_string(),
        },
    ),
    component(
        "collection_check_boxes",
        Section::MoreFields,
        IconName::Check,
        |context| match &context.form {
            Some(form) => format!(
                "<%= {form}.collection_check_boxes :category_ids, Category.all, :id, :name %>"
            ),
            None => "<%= collection_check_boxes :item, :category_ids, Category.all, :id, :name %>"
                .to_string(),
        },
    ),
    component(
        "collection_radio_buttons",
        Section::MoreFields,
        IconName::Circle,
        |context| match &context.form {
            Some(form) => format!(
                "<%= {form}.collection_radio_buttons :category_id, Category.all, :id, :name %>"
            ),
            None => "<%= collection_radio_buttons :item, :category_id, Category.all, :id, :name %>"
                .to_string(),
        },
    ),
    component(
        "grouped_collection_select",
        Section::MoreFields,
        IconName::ChevronDown,
        |context| {
            match &context.form {
            Some(form) => format!(
                "<%= {form}.grouped_collection_select :city_id, Country.all, :cities, :name, :id, :name %>"
            ),
            None => "<%= select_tag :city_id, option_groups_from_collection_for_select(Country.all, :cities, :name, :id, :name) %>".to_string(),
        }
        },
    ),
    component(
        "fields",
        Section::MoreFields,
        IconName::Notepad,
        |context| match &context.form {
            Some(form) => format!("<%= {form}.fields :address do |address_form| %>\n<% end %>"),
            None => "<%= fields :address do |address_form| %>\n<% end %>".to_string(),
        },
    ),
    component("ul", Section::Lists, IconName::ListTree, |_| {
        "<ul>\n  <li>Item</li>\n</ul>".into()
    }),
    component("ol", Section::Lists, IconName::ListTodo, |_| {
        "<ol>\n  <li>Item</li>\n</ol>".into()
    }),
    component("li", Section::Lists, IconName::Dash, |_| {
        "<li>Item</li>".into()
    }),
    component("dl", Section::Lists, IconName::ListTree, |_| {
        "<dl>\n  <dt>Term</dt>\n  <dd>Description</dd>\n</dl>".into()
    }),
    component("dt", Section::Lists, IconName::Dash, |_| {
        "<dt>Term</dt>".into()
    }),
    component("dd", Section::Lists, IconName::Dash, |_| {
        "<dd>Description</dd>".into()
    }),
    component("menu", Section::Lists, IconName::Menu, |_| {
        "<menu>\n  <li>Item</li>\n</menu>".into()
    }),
    component("table", Section::Tables, IconName::Table, |_| {
        "<table>\n  <thead>\n    <tr>\n      <th>Heading</th>\n    </tr>\n  </thead>\n  <tbody>\n    <tr>\n      <td>Cell</td>\n    </tr>\n  </tbody>\n</table>".into()
    }),
    component("tr", Section::Tables, IconName::Dash, |_| {
        "<tr>\n  <td>Cell</td>\n</tr>".into()
    }),
    component("td", Section::Tables, IconName::Dash, |_| {
        "<td>Cell</td>".into()
    }),
    component("th", Section::Tables, IconName::Dash, |_| {
        "<th>Heading</th>".into()
    }),
    component("thead", Section::Tables, IconName::Table, |_| {
        "<thead>\n  <tr>\n    <th>Heading</th>\n  </tr>\n</thead>".into()
    }),
    component("tbody", Section::Tables, IconName::Table, |_| {
        "<tbody>\n  <tr>\n    <td>Cell</td>\n  </tr>\n</tbody>".into()
    }),
    component("tfoot", Section::Tables, IconName::Table, |_| {
        "<tfoot>\n  <tr>\n    <td>Total</td>\n  </tr>\n</tfoot>".into()
    }),
    component("caption", Section::Tables, IconName::Font, |_| {
        "<caption>Caption</caption>".into()
    }),
    component("colgroup", Section::Tables, IconName::Table, |_| {
        "<colgroup>\n  <col>\n</colgroup>".into()
    }),
    component("image_tag", Section::Media, IconName::Image, |_| {
        "<%= image_tag \"image.png\" %>".into()
    }),
    component("img", Section::Media, IconName::Image, |_| {
        "<img src=\"\" alt=\"\">".into()
    }),
    component("figure", Section::Media, IconName::Image, |_| {
        "<figure>\n  <img src=\"\" alt=\"\">\n  <figcaption>Caption</figcaption>\n</figure>".into()
    }),
    component("video", Section::Media, IconName::PlayOutlined, |_| {
        "<video src=\"\" controls></video>".into()
    }),
    component("audio", Section::Media, IconName::AudioOn, |_| {
        "<audio src=\"\" controls></audio>".into()
    }),
    component("iframe", Section::Media, IconName::Screen, |_| {
        "<iframe src=\"\" title=\"\"></iframe>".into()
    }),
    component("video_tag", Section::Media, IconName::PlayOutlined, |_| {
        "<%= video_tag \"video.mp4\", controls: true %>".into()
    }),
    component("audio_tag", Section::Media, IconName::AudioOn, |_| {
        "<%= audio_tag \"sound.mp3\", controls: true %>".into()
    }),
    component("picture_tag", Section::Media, IconName::Image, |_| {
        "<%= picture_tag \"image.webp\", \"image.png\" %>".into()
    }),
    component("picture", Section::Media, IconName::Image, |_| {
        "<picture>\n  <source srcset=\"\" type=\"image/webp\">\n  <img src=\"\" alt=\"\">\n</picture>".into()
    }),
    component("source", Section::Media, IconName::File, |_| {
        "<source src=\"\" type=\"\">".into()
    }),
    component("track", Section::Media, IconName::Font, |_| {
        "<track src=\"\" kind=\"captions\" srclang=\"en\">".into()
    }),
    component("canvas", Section::Media, IconName::Screen, |_| {
        "<canvas width=\"300\" height=\"150\"></canvas>".into()
    }),
    component("svg", Section::Media, IconName::Image, |_| {
        "<svg width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"></svg>".into()
    }),
    component("embed", Section::Media, IconName::Screen, |_| {
        "<embed src=\"\" type=\"\">".into()
    }),
    component("object", Section::Media, IconName::Screen, |_| {
        "<object data=\"\" type=\"\"></object>".into()
    }),
    component(
        "render",
        Section::PartialsAndTurbo,
        IconName::File,
        |context| match &context.model {
            Some(_) => format!("<%= render @{} %>", model_names(context).1),
            None => "<%= render \"partial\" %>".to_string(),
        },
    ),
    component(
        "content_for",
        Section::PartialsAndTurbo,
        IconName::FileCode,
        |_| "<% content_for :title, \"Title\" %>".into(),
    ),
    component(
        "turbo_frame_tag",
        Section::PartialsAndTurbo,
        IconName::Box,
        |_| "<%= turbo_frame_tag \"frame\" do %>\n<% end %>".into(),
    ),
    component(
        "turbo_stream_from",
        Section::PartialsAndTurbo,
        IconName::Rerun,
        |context| {
            let (_, plural) = model_names(context);
            format!("<%= turbo_stream_from :{plural} %>")
        },
    ),
    component(
        "yield",
        Section::PartialsAndTurbo,
        IconName::FileCode,
        |_| "<%= yield %>".into(),
    ),
    component(
        "provide",
        Section::PartialsAndTurbo,
        IconName::FileCode,
        |_| "<% provide :title, \"Title\" %>".into(),
    ),
    component(
        "cache",
        Section::PartialsAndTurbo,
        IconName::Archive,
        |context| {
            let (singular, _) = model_names(context);
            format!("<% cache @{singular} do %>\n<% end %>")
        },
    ),
    component(
        "turbo_frame_tag lazy",
        Section::PartialsAndTurbo,
        IconName::Box,
        |_| "<%= turbo_frame_tag \"frame\", src: root_path, loading: :lazy %>".into(),
    ),
    component(
        "turbo_stream.append",
        Section::PartialsAndTurbo,
        IconName::Rerun,
        |context| {
            let (_, plural) = model_names(context);
            format!("<%= turbo_stream.append \"{plural}\" do %>\n<% end %>")
        },
    ),
    component(
        "turbo_stream.replace",
        Section::PartialsAndTurbo,
        IconName::Rerun,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= turbo_stream.replace @{singular} do %>\n<% end %>")
        },
    ),
    component(
        "turbo_stream.update",
        Section::PartialsAndTurbo,
        IconName::Rerun,
        |context| {
            let (_, plural) = model_names(context);
            format!("<%= turbo_stream.update \"{plural}\" do %>\n<% end %>")
        },
    ),
    component(
        "turbo_stream.remove",
        Section::PartialsAndTurbo,
        IconName::Rerun,
        |context| {
            let (singular, _) = model_names(context);
            format!("<%= turbo_stream.remove @{singular} %>")
        },
    ),
    // Head & Assets: what a layout's <head> holds.
    component("title", Section::Head, IconName::FontSize, |_| {
        "<title><%= content_for(:title) || \"App\" %></title>".into()
    }),
    component("meta", Section::Head, IconName::Info, |_| {
        "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">".into()
    }),
    component("csrf_meta_tags", Section::Head, IconName::Lock, |_| {
        "<%= csrf_meta_tags %>".into()
    }),
    component("csp_meta_tag", Section::Head, IconName::Lock, |_| {
        "<%= csp_meta_tag %>".into()
    }),
    component(
        "stylesheet_link_tag",
        Section::Head,
        IconName::FileCode,
        |_| "<%= stylesheet_link_tag :app, \"data-turbo-track\": \"reload\" %>".into(),
    ),
    component(
        "javascript_importmap_tags",
        Section::Head,
        IconName::FileCode,
        |_| "<%= javascript_importmap_tags %>".into(),
    ),
    component(
        "javascript_include_tag",
        Section::Head,
        IconName::FileCode,
        |_| {
            "<%= javascript_include_tag \"application\", \"data-turbo-track\": \"reload\", type: \"module\" %>"
                .into()
        },
    ),
    component("javascript_tag", Section::Head, IconName::FileCode, |_| {
        "<%= javascript_tag do %>\n<% end %>".into()
    }),
    component("favicon_link_tag", Section::Head, IconName::Image, |_| {
        "<%= favicon_link_tag \"icon.png\" %>".into()
    }),
    component(
        "turbo_refreshes_with",
        Section::Head,
        IconName::Rerun,
        |_| "<%= turbo_refreshes_with method: :morph, scroll: :preserve %>".into(),
    ),
    component(
        "action_cable_meta_tag",
        Section::Head,
        IconName::Server,
        |_| "<%= action_cable_meta_tag %>".into(),
    ),
    component("link", Section::Head, IconName::Link, |_| {
        "<link rel=\"stylesheet\" href=\"\">".into()
    }),
    component("style", Section::Head, IconName::FileCode, |_| {
        "<style>\n</style>".into()
    }),
    component("script", Section::Head, IconName::FileCode, |_| {
        "<script>\n</script>".into()
    }),
    // HTML Form Elements, for forms written without Rails' helpers.
    component("form", Section::HtmlForms, IconName::Notepad, |_| {
        "<form action=\"\" method=\"post\"></form>".into()
    }),
    component("fieldset", Section::HtmlForms, IconName::Box, |_| {
        "<fieldset>\n  <legend>Legend</legend>\n</fieldset>".into()
    }),
    component("label", Section::HtmlForms, IconName::Font, |_| {
        "<label for=\"\">Label</label>".into()
    }),
    component("input", Section::HtmlForms, IconName::CursorIBeam, |_| {
        "<input type=\"text\" name=\"\">".into()
    }),
    component("textarea", Section::HtmlForms, IconName::Notepad, |_| {
        "<textarea name=\"\"></textarea>".into()
    }),
    component("select", Section::HtmlForms, IconName::ChevronDown, |_| {
        "<select name=\"\">\n  <option value=\"\">Option</option>\n</select>".into()
    }),
    component("option", Section::HtmlForms, IconName::Dash, |_| {
        "<option value=\"\">Option</option>".into()
    }),
    component("optgroup", Section::HtmlForms, IconName::ListTree, |_| {
        "<optgroup label=\"Group\">\n  <option value=\"\">Option</option>\n</optgroup>".into()
    }),
    component("datalist", Section::HtmlForms, IconName::ListTree, |_| {
        "<datalist id=\"\">\n  <option value=\"\"></option>\n</datalist>".into()
    }),
    component("legend", Section::HtmlForms, IconName::Font, |_| {
        "<legend>Legend</legend>".into()
    }),
    component("button", Section::HtmlForms, IconName::SquareDot, |_| {
        "<button type=\"submit\">Submit</button>".into()
    }),
    component("output", Section::HtmlForms, IconName::Code, |_| {
        "<output name=\"\"></output>".into()
    }),
    component("progress", Section::HtmlForms, IconName::Dash, |_| {
        "<progress value=\"0\" max=\"100\"></progress>".into()
    }),
    component("meter", Section::HtmlForms, IconName::Dash, |_| {
        "<meter value=\"0\" min=\"0\" max=\"100\"></meter>".into()
    }),
];

/// What a component placed among `ancestors`, outermost first, writes with:
/// the form builder of the innermost form it's in.
pub(crate) fn insert_context(ancestors: &[&Node], view_path: Option<&str>) -> InsertContext {
    let form = ancestors.iter().rev().find_map(|node| {
        let NodeKind::Block { .. } = node.kind else {
            return None;
        };
        let call = node.helper()?;
        matches!(
            call.name.as_str(),
            "form_with" | "form_for" | "fields_for" | "fields"
        )
        .then_some(call.block_variable)
        .flatten()
    });
    let model = view_path.and_then(|path| {
        let folder = path.rsplit('/').nth(1)?;
        (path.contains("app/views/") && folder != "layouts" && folder != "views")
            .then(|| format!("@{}", singularize(folder)))
    });
    InsertContext { form, model }
}

// Edits

/// Where a node goes relative to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Before,
    After,
    /// As the last of its children.
    Inside,
}

/// Edits of the view, in its coordinates before them, and where the node to
/// select starts after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViewEdit {
    pub(crate) edits: Vec<(Range<usize>, String)>,
    pub(crate) select: Option<usize>,
}

/// The default step of indentation of views, as Rails' generators write them.
const INDENT: &str = "  ";

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index)
}

fn indent_at(text: &str, offset: usize) -> &str {
    let start = line_start(text, offset);
    let line = &text[start..line_end(text, offset)];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn starts_line(text: &str, offset: usize) -> bool {
    text[line_start(text, offset)..offset].trim().is_empty()
}

fn ends_line(text: &str, offset: usize) -> bool {
    text[offset..line_end(text, offset)].trim().is_empty()
}

/// `snippet` with every line after its first indented by `indent`.
fn indent_lines(snippet: &str, indent: &str) -> String {
    let mut lines = snippet.split('\n');
    let mut result = lines.next().unwrap_or_default().to_string();
    for line in lines {
        result.push('\n');
        if !line.trim().is_empty() {
            result.push_str(indent);
        }
        result.push_str(line);
    }
    result
}

/// `source`, which starts on a line indented by `indent`, with that
/// indentation taken off its other lines.
fn dedent(source: &str, indent: &str) -> String {
    let mut lines = source.split('\n');
    let mut result = lines.next().unwrap_or_default().to_string();
    for line in lines {
        result.push('\n');
        result.push_str(line.strip_prefix(indent).unwrap_or(line));
    }
    result
}

/// Puts `snippet` relative to `target`, or at the end of the view without
/// one.
pub(crate) fn insert(
    text: &str,
    target: Option<&Node>,
    placement: Placement,
    snippet: &str,
) -> Option<ViewEdit> {
    let Some(target) = target else {
        let at = text.len();
        let prefix = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        return Some(ViewEdit {
            edits: vec![(at..at, format!("{prefix}{snippet}\n"))],
            select: Some(at + prefix.len()),
        });
    };
    let (range, new_text, select) = match placement {
        Placement::Before => {
            let start = target.range.start;
            let indent = indent_at(text, start);
            if starts_line(text, start) {
                let at = line_start(text, start);
                (
                    at..at,
                    format!("{indent}{}\n", indent_lines(snippet, indent)),
                    at + indent.len(),
                )
            } else {
                (start..start, indent_lines(snippet, indent), start)
            }
        }
        Placement::After => {
            let end = target.range.end;
            let indent = indent_at(text, target.range.start);
            if ends_line(text, end) {
                let at = line_end(text, end);
                (
                    at..at,
                    format!("\n{indent}{}", indent_lines(snippet, indent)),
                    at + 1 + indent.len(),
                )
            } else {
                (end..end, indent_lines(snippet, indent), end)
            }
        }
        Placement::Inside => {
            let inner = target.inner.clone()?;
            let container_indent = indent_at(text, target.range.start);
            let child_indent = target
                .children
                .iter()
                .find(|child| child.stands_alone() && starts_line(text, child.range.start))
                .map(|child| indent_at(text, child.range.start).to_string())
                .unwrap_or_else(|| format!("{container_indent}{INDENT}"));
            if text[inner.clone()].trim().is_empty() {
                (
                    inner.clone(),
                    format!(
                        "\n{child_indent}{}\n{container_indent}",
                        indent_lines(snippet, &child_indent)
                    ),
                    inner.start + 1 + child_indent.len(),
                )
            } else if starts_line(text, inner.end) {
                let at = line_start(text, inner.end);
                (
                    at..at,
                    format!("{child_indent}{}\n", indent_lines(snippet, &child_indent)),
                    at + child_indent.len(),
                )
            } else {
                (
                    inner.end..inner.end,
                    indent_lines(snippet, &child_indent),
                    inner.end,
                )
            }
        }
    };
    Some(ViewEdit {
        edits: vec![(range, new_text)],
        select: Some(select),
    })
}

/// What deleting `node` takes out: its lines, when nothing else is on
/// them.
fn removal_range(text: &str, node: &Node) -> Range<usize> {
    let range = node.range.clone();
    if starts_line(text, range.start) && ends_line(text, range.end) {
        let start = line_start(text, range.start);
        let end = (line_end(text, range.end) + 1).min(text.len());
        start..end
    } else {
        range
    }
}

pub(crate) fn delete(text: &str, node: &Node) -> ViewEdit {
    ViewEdit {
        edits: vec![(removal_range(text, node), String::new())],
        select: None,
    }
}

/// The name over a side panel's part.
fn panel_title(title: &'static str) -> Div {
    div().flex_none().px_2().pt_1p5().pb_1().child(
        Label::new(title)
            .size(LabelSize::XSmall)
            .weight(FontWeight::SEMIBOLD)
            .color(Color::Muted),
    )
}

/// A side panel's list, scrolled with its own scrollbar. The scrollbar goes
/// on a wrapper rather than on the list: on the list it would scroll with
/// the items and count toward their height.
fn scrolling_list(
    id: &'static str,
    scroll: &ScrollHandle,
    items: Vec<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<Div> {
    div()
        .flex_1()
        .min_h_0()
        .child(
            v_flex()
                .id(id)
                .size_full()
                .px_1p5()
                .pb_1p5()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(items),
        )
        // Keyed by the list, since a scrollbar keyed by where it's made
        // would follow the first list made there.
        .custom_scrollbars(
            Scrollbars::new(ScrollAxes::Vertical)
                .id(SharedString::from(format!("{id}-scrollbar")))
                .tracked_scroll_handle(scroll),
            window,
            cx,
        )
}

/// The headings, by level.
pub(crate) const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];

/// Makes the element `node` a `new_tag`, in its start tag and its end tag,
/// keeping its attributes and what's in it.
pub(crate) fn rename_element(text: &str, node: &Node, new_tag: &str) -> Option<ViewEdit> {
    let NodeKind::Element { tag, .. } = &node.kind else {
        return None;
    };
    let name_start = node.range.start + 1;
    let name = name_start..name_start + tag.len();
    if !text.get(name.clone())?.eq_ignore_ascii_case(tag) {
        return None;
    }
    let mut edits = vec![(name, new_tag.to_string())];
    let end_tag = format!("</{tag}>");
    let end_start = node.range.end.checked_sub(end_tag.len())?;
    if end_start > node.range.start
        && text
            .get(end_start..node.range.end)
            .is_some_and(|written| written.eq_ignore_ascii_case(&end_tag))
    {
        let end_name = end_start + 2;
        edits.push((end_name..end_name + tag.len(), new_tag.to_string()));
    }
    Some(ViewEdit {
        edits,
        select: Some(node.range.start),
    })
}

/// `node`'s code, as a snippet to put elsewhere.
fn node_source(text: &str, node: &Node) -> String {
    dedent(&text[node.range.clone()], indent_at(text, node.range.start))
}

pub(crate) fn duplicate(text: &str, node: &Node) -> Option<ViewEdit> {
    insert(text, Some(node), Placement::After, &node_source(text, node))
}

/// The nodes the Structure view lists just before and just after the node
/// at `start`, among its parent's children. Blank text isn't listed.
pub(crate) fn neighbors(nodes: &[Node], start: usize) -> (Option<&Node>, Option<&Node>) {
    let ancestors = ancestry(nodes, start);
    if ancestors
        .last()
        .is_none_or(|node| node.range.start != start)
    {
        return (None, None);
    }
    let siblings = match ancestors
        .len()
        .checked_sub(2)
        .and_then(|index| ancestors.get(index))
    {
        Some(parent) => parent.children.as_slice(),
        None => nodes,
    };
    let listed = siblings
        .iter()
        .filter(|node| !matches!(&node.kind, NodeKind::Text(text) if text.trim().is_empty()))
        .collect::<Vec<_>>();
    let Some(position) = listed.iter().position(|node| node.range.start == start) else {
        return (None, None);
    };
    let previous = position
        .checked_sub(1)
        .and_then(|index| listed.get(index))
        .copied();
    (previous, listed.get(position + 1).copied())
}

/// What the Structure view's Add New Item puts for `node`, as Delphi's adds
/// an item to a collection: an item in a list, table, row, select or
/// definition list, or another item after an item of one. Gives where the
/// item goes, by the start of the node it's put relative to.
pub(crate) fn new_item(node: &Node) -> Option<(usize, Placement, String)> {
    let tag = node.tag()?;
    let start = node.range.start;
    let item = match tag.as_str() {
        "ul" | "ol" | "menu" => (start, Placement::Inside, "<li></li>".to_string()),
        "li" => (start, Placement::After, "<li></li>".to_string()),
        "select" | "datalist" | "optgroup" => {
            (start, Placement::Inside, "<option></option>".to_string())
        }
        "option" => (start, Placement::After, "<option></option>".to_string()),
        "dl" => (start, Placement::Inside, "<dt></dt>\n<dd></dd>".to_string()),
        "dt" | "dd" => (start, Placement::After, format!("<{tag}></{tag}>")),
        "td" | "th" => (start, Placement::After, format!("<{tag}></{tag}>")),
        "tr" => (start, Placement::After, empty_row(Some(node))),
        "table" | "thead" | "tbody" | "tfoot" => {
            // A table's rows go in its body when it has one.
            let rows = node
                .children
                .iter()
                .rfind(|child| child.tag().as_deref() == Some("tbody"))
                .unwrap_or(node);
            let last_row = rows
                .children
                .iter()
                .rfind(|child| child.tag().as_deref() == Some("tr"));
            (rows.range.start, Placement::Inside, empty_row(last_row))
        }
        _ => return None,
    };
    Some(item)
}

/// A row with an empty cell for each of `row`'s, or with one cell.
fn empty_row(row: Option<&Node>) -> String {
    let mut cells = row
        .map(|row| {
            row.children
                .iter()
                .filter_map(|child| child.tag().filter(|tag| tag == "td" || tag == "th"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if cells.is_empty() {
        cells.push("td".to_string());
    }
    let cells = cells
        .iter()
        .map(|tag| format!("  <{tag}></{tag}>"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("<tr>\n{cells}\n</tr>")
}

/// Moves `node` relative to `target`, or `None` when the target is in the
/// node.
pub(crate) fn move_node(
    text: &str,
    node: &Node,
    target: Option<&Node>,
    placement: Placement,
) -> Option<ViewEdit> {
    if let Some(target) = target
        && node.range.start <= target.range.start
        && target.range.end <= node.range.end
    {
        return None;
    }
    let removal = removal_range(text, node);
    let inserted = insert(text, target, placement, &node_source(text, node))?;
    let (insert_range, insert_text) = inserted.edits.into_iter().next()?;
    if insert_range.start < removal.end && removal.start < insert_range.end
        || (removal.start < insert_range.start && insert_range.start < removal.end)
    {
        return None;
    }
    let select = inserted.select.map(|select| {
        if insert_range.start >= removal.end {
            select - removal.len()
        } else {
            select
        }
    });
    let edits = if insert_range.start == removal.end {
        vec![(removal.start..insert_range.end, insert_text)]
    } else if insert_range.end == removal.start {
        vec![(insert_range.start..removal.end, insert_text)]
    } else {
        let mut edits = vec![(removal, String::new()), (insert_range, insert_text)];
        edits.sort_by_key(|(range, _)| range.start);
        edits
    };
    Some(ViewEdit { edits, select })
}

/// Sets the attribute `name` of `element` to `value`, adding it when it's
/// missing and taking it out when `value` is empty.
pub(crate) fn set_attribute(
    text: &str,
    element: &Node,
    name: &str,
    value: &str,
) -> Option<(Range<usize>, String)> {
    let NodeKind::Element { open_tag_end, .. } = &element.kind else {
        return None;
    };
    // A value with ERB in it is Ruby's to escape.
    let escaped = if value.contains("<%") {
        value.to_string()
    } else {
        value.replace('"', "&quot;")
    };
    let written = format!("{name}=\"{escaped}\"");
    if let Some(attribute) = element.attribute(name) {
        if value.is_empty() {
            let before = &text[..attribute.range.start];
            let start = before.trim_end().len();
            return Some((start..attribute.range.end, String::new()));
        }
        return Some((attribute.range.clone(), written));
    }
    if value.is_empty() {
        return None;
    }
    let at = attribute_insert_at(text, *open_tag_end)?;
    Some((at..at, format!(" {written}")))
}

/// Where a new attribute goes in an open tag ending at `open_tag_end`: after
/// the last one, before `>` or `/>`.
fn attribute_insert_at(text: &str, open_tag_end: usize) -> Option<usize> {
    let mut at = open_tag_end.checked_sub(1)?;
    if text.get(at..open_tag_end) != Some(">") {
        return None;
    }
    if text[..at].ends_with('/') {
        at -= 1;
    }
    Some(text[..at].trim_end().len())
}

/// Puts the boolean attribute `name` on `element` bare, as in `required`,
/// or takes it out.
pub(crate) fn set_flag_attribute(
    text: &str,
    element: &Node,
    name: &str,
    on: bool,
) -> Option<(Range<usize>, String)> {
    let NodeKind::Element { open_tag_end, .. } = &element.kind else {
        return None;
    };
    match (element.attribute(name), on) {
        (Some(attribute), true) => Some((attribute.range.clone(), name.to_string())),
        (Some(attribute), false) => {
            let start = text[..attribute.range.start].trim_end().len();
            Some((start..attribute.range.end, String::new()))
        }
        (None, true) => {
            let at = attribute_insert_at(text, *open_tag_end)?;
            Some((at..at, format!(" {name}")))
        }
        (None, false) => None,
    }
}

/// Sets the text of `node`: a text node, or an element holding only text or
/// nothing.
pub(crate) fn set_text(text: &str, node: &Node, value: &str) -> Option<(Range<usize>, String)> {
    match &node.kind {
        NodeKind::Text(_) => Some((node.range.clone(), value.to_string())),
        NodeKind::Element { .. } => match node.children.as_slice() {
            [child] if matches!(child.kind, NodeKind::Text(_)) => {
                Some((child.range.clone(), value.to_string()))
            }
            [] => {
                let inner = node.inner.clone()?;
                text[inner.clone()]
                    .trim()
                    .is_empty()
                    .then(|| (inner, value.to_string()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Replaces the Ruby of an ERB tag.
pub(crate) fn set_ruby(node: &Node, code: &str) -> Option<(Range<usize>, String)> {
    let ruby = node.ruby()?;
    Some((ruby.range.clone(), code.to_string()))
}

/// Which argument of a helper call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArgumentSlot {
    Positional(usize),
    Keyword(String),
}

/// Sets an argument of `call` to the Ruby `value`, adding it when it's
/// missing and taking it out when `value` is empty.
pub(crate) fn set_argument(
    call: &HelperCall,
    slot: &ArgumentSlot,
    value: &str,
) -> Option<(Range<usize>, String)> {
    let existing = match slot {
        ArgumentSlot::Positional(index) => call.positional().nth(*index),
        ArgumentSlot::Keyword(key) => call.keyword(key),
    };
    let value = value.trim();
    if let Some(argument) = existing {
        if !value.is_empty() {
            return Some((argument.value_range.clone(), value.to_string()));
        }
        let index = call
            .arguments
            .iter()
            .position(|other| other.range == argument.range)?;
        let range = if index > 0 {
            call.arguments.get(index - 1)?.range.end..argument.range.end
        } else if let Some(next) = call.arguments.get(index + 1) {
            argument.range.start..next.range.start
        } else if call.parenthesized {
            argument.range.clone()
        } else {
            call.name_end..argument.range.end
        };
        return Some((range, String::new()));
    }
    if value.is_empty() {
        return None;
    }
    let written = match slot {
        ArgumentSlot::Positional(index) => {
            if *index != call.positional().count() {
                return None;
            }
            // A positional argument goes before the keyword ones.
            if let Some(first_keyword) = call
                .arguments
                .iter()
                .find(|argument| argument.key.is_some())
            {
                let at = first_keyword.range.start;
                return Some((at..at, format!("{value}, ")));
            }
            value.to_string()
        }
        ArgumentSlot::Keyword(key) => {
            let plain = identifier_end(key, 0) == Some(key.len());
            if plain {
                format!("{key}: {value}")
            } else {
                format!("\"{key}\": {value}")
            }
        }
    };
    let at = call.append_at;
    let separator = if !call.arguments.is_empty() {
        ", "
    } else if call.parenthesized {
        ""
    } else {
        " "
    };
    Some((at..at, format!("{separator}{written}")))
}

/// How the inspector shows an argument: a string literal as its text, and
/// anything else as Ruby.
pub(crate) fn argument_text(argument: &str) -> (String, bool) {
    match unquote(argument) {
        Some(text) if !argument.contains("#{") => (text, true),
        _ => (argument.to_string(), false),
    }
}

/// The Ruby of what's typed in the inspector for an argument shown as text
/// when `as_text`.
pub(crate) fn argument_code(typed: &str, as_text: bool) -> String {
    if as_text && !typed.is_empty() {
        ruby_string(typed)
    } else {
        typed.to_string()
    }
}

mod choices;
mod smart_tags;

use smart_tags::COLUMNS_WITHOUT_FIELDS;
use smart_tags::{
    SmartEntry, SmartTagFacts, SmartTask, has_smart_tag, images, partial_file, smart_tag,
    smart_tag_reads, stimulus_controllers,
};

// The designer

actions!(
    erb_editor,
    [
        /// Deletes the selected element from the view.
        DeleteElement,
        /// Puts a copy of the selected element after it.
        DuplicateElement,
        /// Selects the element the selected one is in.
        SelectParent,
        /// Shows the code, with the cursor on the selected element.
        ShowElementInCode,
        /// Selects the element listed above the selected one in the
        /// Structure view.
        SelectPrevious,
        /// Selects the element listed below the selected one in the
        /// Structure view.
        SelectNext,
        /// Opens the selected element in the Structure view, or selects its
        /// first child when it's open.
        SelectFirstChild,
        /// Closes the selected element in the Structure view, or selects its
        /// parent when it's closed.
        CollapseOrSelectParent,
        /// Puts the selected element before the one above it.
        MoveElementUp,
        /// Puts the selected element after the one below it.
        MoveElementDown,
        /// Copies the selected elements' code.
        CopyElement,
        /// Copies the selected elements' code and deletes them.
        CutElement,
        /// Puts the copied code after the selected element.
        PasteElement,
    ]
);

const PALETTE_WIDTH: Pixels = px(220.);
const INSPECTOR_WIDTH: Pixels = px(260.);
/// The narrowest a side panel can be made: the search field's least width,
/// with its padding.
const MIN_PANEL_WIDTH: Pixels = px(208.);
/// How much of the designer's width the canvas keeps when a side panel is
/// widened.
const MIN_CANVAS_WIDTH: Pixels = px(240.);
const RESIZE_HANDLE_WIDTH: Pixels = px(6.);
/// How far each level of the Structure view's tree is indented: the width
/// of a row's chevron and the gap after it, so a child's chevron is under
/// its parent's icon.
const STRUCTURE_INDENT: Pixels = px(14.);

/// A side panel of the designer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidePanel {
    Palette,
    Inspector,
}

/// The edge of a side panel being dragged to resize it.
struct DraggedPanelEdge(SidePanel);

impl Render for DraggedPanelEdge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}
/// The line between the Structure view and the Object Inspector being
/// dragged to share their height out.
struct DraggedStructureEdge;

impl Render for DraggedStructureEdge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The shortest the Structure view and the Object Inspector can be made.
const MIN_STRUCTURE_HEIGHT: Pixels = px(80.);

/// How wide the inspector's names column starts.
const LABEL_WIDTH: Pixels = px(120.);
const MIN_LABEL_WIDTH: Pixels = px(72.);

/// The line between the inspector's names and values, being dragged to
/// resize the names column.
struct DraggedLabelEdge;

impl Render for DraggedLabelEdge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// Elements a browser lays out in a line with the text around them.
const INLINE_TAGS: &[&str] = &[
    "a", "abbr", "b", "br", "button", "cite", "code", "em", "i", "img", "input", "kbd", "label",
    "mark", "q", "s", "samp", "select", "small", "span", "strong", "sub", "sup", "svg", "textarea",
    "time", "u", "var",
];

/// Elements that hold a line of text, rather than other elements.
const TEXT_TAGS: &[&str] = &[
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "blockquote",
    "pre",
    "dt",
    "dd",
    "figcaption",
    "caption",
    "legend",
    "summary",
    "li",
    "td",
    "th",
];

/// Positional arguments the inspector shows as text rather than Ruby when
/// they're added.
const TEXT_ARGUMENTS: &[&str] = &["Text", "Email", "Source", "Id"];

/// A node's own style: an element's `style` attribute, or a helper's
/// `style:` option.
struct Styling {
    /// The declarations of its style, as written.
    style: String,
    /// Whether the style is plain text the inspector can change, rather
    /// than ERB or Ruby.
    editable: bool,
}

/// The tag a helper puts on the page.
fn helper_tag(call: &HelperCall, look: Look) -> String {
    let tag = match look {
        Look::Link => "a",
        Look::Button if call.name.starts_with("submit") => "input",
        Look::Button => "button",
        Look::TextField | Look::CheckBox => "input",
        Look::TextArea => "textarea",
        Look::Select => "select",
        Look::Label => "label",
        Look::Image => "img",
        Look::Container => match call.name.as_str() {
            "form_with" | "form_for" | "form_tag" => "form",
            "turbo_frame_tag" => "turbo-frame",
            "content_tag" => {
                return call
                    .positional_code(0)
                    .map(|tag| {
                        tag.trim_start_matches(':')
                            .trim_matches('"')
                            .to_ascii_lowercase()
                    })
                    .unwrap_or_default();
            }
            _ => "",
        },
        Look::Render => "",
    };
    tag.to_string()
}

fn styling(node: &Node) -> Option<Styling> {
    match &node.kind {
        NodeKind::Element { .. } => {
            let style = node
                .attribute("style")
                .and_then(|attribute| attribute.value.clone())
                .unwrap_or_default();
            Some(Styling {
                editable: !style.contains("<%"),
                style,
            })
        }
        NodeKind::Output(_) | NodeKind::Block { .. } => {
            let call = node.helper()?;
            let look = call.spec()?.look;
            if look == Look::Render {
                return None;
            }
            // Ruby that isn't a string can't be read until the page runs.
            let (style, editable) = call
                .keyword("style")
                .map(|argument| argument_text(&argument.value))
                .unwrap_or((String::new(), true));
            Some(Styling { style, editable })
        }
        _ => None,
    }
}

/// The groups of the Style tab, in the order it lists them: from how the
/// box is laid out to what it does under the pointer.
const STYLE_GROUPS: &[&str] = &[
    "Layout",
    "Flex and Grid",
    "Size",
    "Spacing",
    "Text",
    "Background",
    "Border",
    "Effects",
    "Interaction",
    "Other",
];

/// The group of the Style tab the CSS property `name` is listed in.
fn style_group(name: &str) -> &'static str {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    match name {
        "display" | "position" | "top" | "right" | "bottom" | "left" | "inset" | "z-index"
        | "float" | "clear" | "box-sizing" | "visibility" => "Layout",
        _ if starts(&["overflow-x", "overflow-y"]) || name == "overflow" => "Layout",
        "gap" | "row-gap" | "column-gap" | "order" => "Flex and Grid",
        _ if starts(&["flex", "grid", "justify-", "align-", "place-"]) => "Flex and Grid",
        "aspect-ratio" | "object-fit" | "object-position" => "Size",
        _ if starts(&["width", "height", "min-", "max-"]) => "Size",
        _ if starts(&["margin", "padding"]) => "Spacing",
        "color" | "line-height" | "letter-spacing" | "white-space" | "word-break"
        | "overflow-wrap" | "vertical-align" | "list-style" => "Text",
        _ if starts(&["font", "text-"]) => "Text",
        _ if starts(&["background"]) => "Background",
        _ if starts(&["border", "outline"]) => "Border",
        "opacity" | "box-shadow" | "filter" | "backdrop-filter" | "transition" | "animation" => {
            "Effects"
        }
        _ if starts(&["transform"]) => "Effects",
        "cursor" | "pointer-events" | "user-select" => "Interaction",
        _ => "Other",
    }
}

/// The inspector's Style rows for a node styled by `styling`: every CSS
/// property and any others its style sets, by group, each group in the
/// catalog's order.
fn style_properties(styling: &Styling) -> Vec<Property> {
    let declarations = css::parse_declarations(&styling.style);
    let value = |name: &str| {
        declarations
            .iter()
            .rev()
            .find(|declaration| declaration.name == name)
            .map(|declaration| declaration.value.clone())
            .unwrap_or_default()
    };
    let mut names = catalog::CSS_PROPERTIES
        .iter()
        .map(|def| (def.name.to_string(), def.kind))
        .collect::<Vec<_>>();
    for declaration in &declarations {
        if !names.iter().any(|(name, _)| *name == declaration.name) {
            names.push((declaration.name.clone(), Kind::Text));
        }
    }
    names.sort_by_key(|(name, _)| {
        STYLE_GROUPS
            .iter()
            .position(|group| *group == style_group(name))
    });
    names
        .into_iter()
        .map(|(name, kind)| Property {
            label: name.clone().into(),
            group: style_group(&name),
            kind,
            value: value(&name),
            target: PropertyTarget::Style(name),
            as_text: true,
        })
        .collect()
}

/// Whether a click adds to the selection, or takes out of it, rather than
/// selecting only what's clicked.
fn adds_to_selection(event: &ClickEvent, cx: &App) -> bool {
    let modifiers = event.modifiers();
    modifiers.shift || modifiers.secondary(cx)
}

/// The unit a length is written in when it has none yet: `rem`, so a size
/// follows the reader's font size.
const DEFAULT_LENGTH_UNIT: &str = "rem";

/// How much a length in `unit` steps: a quarter of a `rem` or `em`, the
/// spacing scale most designs use, and one of anything else.
fn length_step(unit: &str) -> f64 {
    match unit {
        "rem" | "em" => 0.25,
        _ => 1.,
    }
}

/// How a CSS property that takes a number steps: by how much, and in which
/// unit when it has none yet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NumberStep {
    step: f64,
    unit: &'static str,
}

fn number_step(name: &str) -> Option<NumberStep> {
    let plain = |step| Some(NumberStep { step, unit: "" });
    match name {
        "opacity" => plain(0.05),
        "z-index" | "order" | "flex-grow" | "flex-shrink" => plain(1.),
        "font-weight" => plain(100.),
        "line-height" => plain(0.1),
        "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height" | "gap"
        | "row-gap" | "column-gap" | "font-size" | "letter-spacing" | "border-width"
        | "border-radius" | "top" | "right" | "bottom" | "left" | "outline-offset"
        | "text-indent" | "flex-basis" | "margin" | "padding" => Some(NumberStep {
            step: length_step(DEFAULT_LENGTH_UNIT),
            unit: DEFAULT_LENGTH_UNIT,
        }),
        name if name.starts_with("margin-") || name.starts_with("padding-") => Some(NumberStep {
            step: length_step(DEFAULT_LENGTH_UNIT),
            unit: DEFAULT_LENGTH_UNIT,
        }),
        _ => None,
    }
}

/// A value that's one number with its unit, such as `12px` or `1.5`.
fn parse_number(value: &str) -> Option<(f64, &str)> {
    let value = value.trim();
    let split = value
        .char_indices()
        .find(|(index, character)| {
            !(character.is_ascii_digit()
                || *character == '.'
                || (*index == 0 && matches!(character, '-' | '+')))
        })
        .map_or(value.len(), |(index, _)| index);
    let (number, unit) = value.split_at(split);
    let unit_is_word = unit == "%"
        || unit
            .chars()
            .all(|character| character.is_ascii_alphabetic());
    if !unit_is_word {
        return None;
    }
    Some((number.parse().ok()?, unit))
}

fn format_number(number: f64) -> String {
    let rounded = format!("{:.2}", number);
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    match trimmed {
        "-0" | "" => "0".to_string(),
        trimmed => trimmed.to_string(),
    }
}

/// `value` moved by `steps` steps of the property `name`, or `None` when
/// it isn't one number. An unset value starts from zero.
fn stepped_value(name: &str, value: &str, steps: f64) -> Option<String> {
    let step = number_step(name)?;
    let (number, unit) = if value.trim().is_empty() {
        (0., step.unit)
    } else {
        parse_number(value)?
    };
    // A unitless zero takes the property's unit, so `0` becomes `0.25rem`.
    let unit = if unit.is_empty() && number == 0. {
        step.unit
    } else {
        unit
    };
    let size = if step.unit.is_empty() {
        step.step
    } else {
        length_step(unit)
    };
    let mut number = number + size * steps;
    if name == "opacity" {
        number = number.clamp(0., 1.);
    }
    if name == "font-weight" {
        number = number.clamp(100., 900.);
    }
    Some(format!("{}{unit}", format_number(number)))
}

/// `value` as typed for the length property `name`, its bare numbers given
/// a unit as CSS needs: the one `previous`, its value before, was in, or
/// `rem`. `5` becomes `5rem`, and `0` stays.
fn with_length_units(name: &str, value: &str, previous: &str) -> String {
    let Some(step) = number_step(name).filter(|step| !step.unit.is_empty()) else {
        return value.to_string();
    };
    let unit = previous
        .split_whitespace()
        .find_map(|part| parse_number(part).map(|(_, unit)| unit))
        .filter(|unit| !unit.is_empty())
        .unwrap_or(step.unit);
    value
        .split_whitespace()
        .map(|part| match parse_number(part) {
            Some((number, "")) if number != 0. => format!("{part}{unit}"),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The weights CSS names, from 100 to 900.
const FONT_WEIGHTS: &[(u16, &str)] = &[
    (100, "Thin"),
    (200, "Extra Light"),
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "Semibold"),
    (700, "Bold"),
    (800, "Extra Bold"),
    (900, "Black"),
];

/// A font's name as `font-family` takes it: quoted when it's more than one
/// word, with a generic family to fall back on.
fn font_family_value(font: &str) -> String {
    let fallback = if font.to_lowercase().contains("mono") {
        "monospace"
    } else {
        "sans-serif"
    };
    if font.contains(' ') {
        format!("\"{font}\", {fallback}")
    } else {
        format!("{font}, {fallback}")
    }
}

/// The value being dragged on a number property's name.
#[derive(Clone, Debug)]
struct Scrub {
    target: PropertyTarget,
    origin_x: Pixels,
    origin: String,
}

/// What a drag on a number property's name carries.
struct DraggedNumber;

impl Render for DraggedNumber {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The edit that makes `value` the value of `property` of `node`. A heading's
/// level takes two edits, which `rename_element` makes.
fn property_edit(
    text: &str,
    node: &Node,
    property: &Property,
    value: &str,
) -> Option<(Range<usize>, String)> {
    match &property.target {
        PropertyTarget::Attribute(name) if property.kind == Kind::Flag => {
            set_flag_attribute(text, node, name, value == "true")
        }
        PropertyTarget::Attribute(name) => set_attribute(text, node, name, value),
        PropertyTarget::Text => {
            if value.trim().is_empty() && matches!(node.kind, NodeKind::Text(_)) {
                delete(text, node).edits.into_iter().next()
            } else {
                set_text(text, node, value)
            }
        }
        PropertyTarget::Argument(slot) => node
            .helper()
            .and_then(|call| set_argument(&call, slot, &argument_code(value, property.as_text))),
        PropertyTarget::Ruby if value.trim().is_empty() => None,
        PropertyTarget::Ruby => set_ruby(node, value.trim()),
        PropertyTarget::Style(name) => {
            styling(node)
                .filter(|styling| styling.editable)
                .and_then(|styling| {
                    set_style(
                        text,
                        node,
                        &css::set_declaration(&styling.style, name, value),
                    )
                })
        }
        PropertyTarget::Tag => None,
    }
}

/// The edit that makes `style` the node's style: an element's attribute, or
/// a helper's option.
fn set_style(text: &str, node: &Node, style: &str) -> Option<(Range<usize>, String)> {
    match &node.kind {
        NodeKind::Element { .. } => set_attribute(text, node, "style", style),
        _ => node.helper().and_then(|call| {
            set_argument(
                &call,
                &ArgumentSlot::Keyword("style".to_string()),
                &argument_code(style, true),
            )
        }),
    }
}

/// The class list with `class` added, or taken out when it's in it.
fn toggle_class(classes: &str, class: &str) -> String {
    let mut list = classes.split_whitespace().collect::<Vec<_>>();
    if list.contains(&class) {
        list.retain(|existing| *existing != class);
    } else {
        list.push(class);
    }
    list.join(" ")
}

/// Whether `property` is the class list, written as text.
fn is_class_field(property: &Property) -> bool {
    property.as_text
        && matches!(
            &property.target,
            PropertyTarget::Attribute(name) | PropertyTarget::Argument(ArgumentSlot::Keyword(name))
                if name == "class"
        )
}

/// How the inspector sums up a rule: its declarations on one line.
fn rule_summary(rule: &css::Rule) -> String {
    shorten(&css::write_declarations(&rule.declarations), 60)
}

fn is_inline(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Text(_) => true,
        NodeKind::Output(_) => node
            .helper()
            .and_then(|call| call.spec().map(|spec| spec.look))
            .is_none_or(|look| look != Look::Render && look != Look::Container),
        NodeKind::Element { .. } => node
            .tag()
            .is_some_and(|tag| INLINE_TAGS.contains(&tag.as_str())),
        _ => false,
    }
}

/// The icon the palette gives the node's component, or one for its kind.
fn node_icon(node: &Node) -> IconName {
    let name = match &node.kind {
        NodeKind::Element { tag, .. } => tag.to_ascii_lowercase(),
        _ => node
            .helper()
            .filter(|call| call.spec().is_some())
            .map(|call| call.name)
            .unwrap_or_default(),
    };
    if let Some(component) = COMPONENTS.iter().find(|component| component.name == name) {
        return component.icon;
    }
    match &node.kind {
        NodeKind::Element { .. } => IconName::Box,
        NodeKind::Text(_) => IconName::Font,
        NodeKind::Comment(_) => IconName::Hash,
        _ => IconName::Code,
    }
}

/// Whether a component added to `node` goes in it rather than after it.
fn holds_components(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Block { .. } | NodeKind::Branch(_) => node.inner.is_some(),
        NodeKind::Element { .. } => {
            node.inner.is_some()
                && !is_inline(node)
                && node
                    .tag()
                    .is_some_and(|tag| !TEXT_TAGS.contains(&tag.as_str()))
        }
        _ => false,
    }
}

fn shorten(text: &str, length: usize) -> String {
    let mut characters = text.chars();
    let shortened = characters.by_ref().take(length).collect::<String>();
    if characters.next().is_some() {
        format!("{shortened}…")
    } else {
        shortened
    }
}

/// Whether the CSS property `name` takes a color, which the inspector picks
/// with the color picker.
fn is_color_property(name: &str) -> bool {
    name.contains("color") || matches!(name, "background" | "fill" | "stroke")
}

/// How the path bar and the drag preview name a node.
fn node_label(node: &Node) -> String {
    match &node.kind {
        NodeKind::Element { tag, .. } => {
            let mut label = tag.to_ascii_lowercase();
            if let Some(id) = node.attribute("id").and_then(|id| id.value.as_deref())
                && !id.is_empty()
            {
                label.push('#');
                label.push_str(&shorten(id, 20));
            }
            if let Some(class) = node
                .attribute("class")
                .and_then(|class| class.value.as_deref())
                .and_then(|class| class.split_whitespace().next())
            {
                label.push('.');
                label.push_str(&shorten(class, 20));
            }
            label
        }
        NodeKind::Text(text) => format!("\"{}\"", shorten(text, 24)),
        NodeKind::Output(ruby) => match node.helper().filter(|call| call.spec().is_some()) {
            Some(call) => match call.receiver {
                Some(receiver) => format!("{receiver}.{}", call.name),
                None => call.name,
            },
            None => format!("<%= {} %>", shorten(&ruby.code, 28)),
        },
        NodeKind::Code(ruby) => format!("<% {} %>", shorten(&ruby.code, 28)),
        NodeKind::Block { ruby, .. } => match node.helper().filter(|call| call.spec().is_some()) {
            Some(call) => call.name,
            None => shorten(&block_caption(&ruby.code), 32),
        },
        NodeKind::Branch(ruby) => shorten(&ruby.code, 32),
        NodeKind::Comment(text) => shorten(text, 32),
    }
}

/// Whether `path` is an HTML view the designer opens, such as
/// `app/views/posts/_form.html.erb`.
pub(crate) fn is_view_path(path: &str) -> bool {
    path.ends_with(".html.erb")
}

pub(crate) struct ErbVisualEditor;

impl VisualEditorProvider for ErbVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_view_path(file.path().as_unix_str()))
    }

    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle> {
        let workspace_handle = cx.weak_entity();
        let project = workspace.project().clone();
        Box::new(cx.new(|cx| ErbDesigner::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<ErbDesigner>()?
            .read(cx)
            .selected_point(cx)
    }

    fn label(&self) -> &'static str {
        "Design"
    }
}

/// Something dragged in the designer: a node of the view, or a component of
/// the palette.
#[derive(Clone)]
struct DesignerDrag {
    designer: EntityId,
    source: DragSource,
}

#[derive(Clone, Copy)]
enum DragSource {
    Node(usize),
    Component(usize),
    /// An item the user added to the palette, by its place among them.
    Custom(usize),
}

/// The margin and the padding of a box styled `style`, laid out in a box
/// `basis` pixels wide, tinted over it as a browser's inspector shows them:
/// the padding inside its border, and the margin outside.
fn box_model_overlay(style: &css::ComputedStyle, basis: f32, cx: &App) -> Vec<gpui::Div> {
    let status = cx.theme().status();
    let margin_color = status.warning.opacity(0.25);
    let padding_color = status.success.opacity(0.25);
    let margin = |dimension: &css::Dimension| match dimension {
        css::Dimension::Length(length) => length.resolve(basis).max(0.),
        _ => 0.,
    };
    let padding = |length: &css::Length| length.resolve(basis).max(0.);
    let (padding_top, padding_right, padding_bottom, padding_left) = (
        padding(&style.padding.top),
        padding(&style.padding.right),
        padding(&style.padding.bottom),
        padding(&style.padding.left),
    );
    let (margin_top, margin_right, margin_bottom, margin_left) = (
        margin(&style.margin.top),
        margin(&style.margin.right),
        margin(&style.margin.bottom),
        margin(&style.margin.left),
    );
    let border = &style.border;
    let strip = |color: Hsla| div().absolute().bg(color);
    let mut strips = Vec::new();
    if padding_top > 0. {
        strips.push(
            strip(padding_color)
                .top_0()
                .left_0()
                .right_0()
                .h(px(padding_top)),
        );
    }
    if padding_bottom > 0. {
        strips.push(
            strip(padding_color)
                .bottom_0()
                .left_0()
                .right_0()
                .h(px(padding_bottom)),
        );
    }
    if padding_left > 0. {
        strips.push(
            strip(padding_color)
                .top(px(padding_top))
                .bottom(px(padding_bottom))
                .left_0()
                .w(px(padding_left)),
        );
    }
    if padding_right > 0. {
        strips.push(
            strip(padding_color)
                .top(px(padding_top))
                .bottom(px(padding_bottom))
                .right_0()
                .w(px(padding_right)),
        );
    }
    let outer_left = border.left.width + margin_left;
    let outer_right = border.right.width + margin_right;
    if margin_top > 0. {
        strips.push(
            strip(margin_color)
                .top(px(-(border.top.width + margin_top)))
                .left(px(-outer_left))
                .right(px(-outer_right))
                .h(px(margin_top)),
        );
    }
    if margin_bottom > 0. {
        strips.push(
            strip(margin_color)
                .bottom(px(-(border.bottom.width + margin_bottom)))
                .left(px(-outer_left))
                .right(px(-outer_right))
                .h(px(margin_bottom)),
        );
    }
    if margin_left > 0. {
        strips.push(
            strip(margin_color)
                .top(px(-border.top.width))
                .bottom(px(-border.bottom.width))
                .left(px(-outer_left))
                .w(px(margin_left)),
        );
    }
    if margin_right > 0. {
        strips.push(
            strip(margin_color)
                .top(px(-border.top.width))
                .bottom(px(-border.bottom.width))
                .right(px(-outer_right))
                .w(px(margin_right)),
        );
    }
    strips
}

/// The route a `link_to` or `button_to` goes to, by its name, as
/// `edit_customer` for `edit_customer_path(customer)`.
fn link_route(node: &Node) -> Option<String> {
    let call = node.helper()?;
    if !matches!(
        call.name.as_str(),
        "link_to" | "button_to" | "link_to_if" | "link_to_unless"
    ) {
        return None;
    }
    // With a block the path comes first, as the block is the text; the
    // `_if` and `_unless` forms take a condition before it all.
    let block = matches!(node.kind, NodeKind::Block { .. });
    let conditional = call.name.ends_with("_if") || call.name.ends_with("_unless");
    let index = usize::from(!block) + usize::from(conditional);
    smart_tags::route_name(&call.positional().nth(index)?.value)
}

/// What a component the user added to the palette fills its placeholders in
/// with in `context`.
fn palette_placement(context: &InsertContext) -> palette_item_dialog::Placement {
    palette_item_dialog::Placement {
        model: model_names(context).0,
        form: context.form.clone(),
    }
}

/// A palette item dragged as text, so the code editor takes it too: its
/// `item` is the component's index, or past the components, a custom item's.
fn palette_drag(dragged: &DraggedText) -> DesignerDrag {
    DesignerDrag {
        designer: dragged.source,
        source: match dragged.item.checked_sub(COMPONENTS.len()) {
            Some(custom) => DragSource::Custom(custom),
            None => DragSource::Component(dragged.item),
        },
    }
}

/// A palette item's tooltip: what it does, and the code it adds.
fn code_tooltip(
    description: impl Into<SharedString>,
    code: Option<String>,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let description = description.into();
    let code = code.map(SharedString::from);
    Tooltip::element(move |_, cx| {
        v_flex()
            .max_w(px(420.))
            .gap_1()
            .child(Label::new(description.clone()).size(LabelSize::Small))
            .when_some(code.clone(), |tooltip, code| {
                tooltip.child(
                    div()
                        .p_1()
                        .rounded_sm()
                        .bg(cx.theme().colors().editor_background)
                        .child(
                            Label::new(shorten(&code, 600))
                                .size(LabelSize::XSmall)
                                .buffer_font(cx),
                        ),
                )
            })
            .into_any_element()
    })
}

/// What shows under the pointer while dragging.
struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(cx.theme().colors().elevated_surface_background)
            .border_1()
            .border_color(cx.theme().colors().border)
            .child(
                Label::new(self.label.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx),
            )
    }
}

/// Where a drop puts what's dragged: relative to the node starting at `node`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DropTarget {
    node: usize,
    placement: Placement,
}

/// A block's Ruby without its `do` and block variables, as in
/// `form_with(model: customer)`.
fn block_caption(code: &str) -> String {
    let code = code.trim();
    let without_variables = match code.rfind(" do |") {
        Some(index) if code.ends_with('|') => &code[..index],
        _ => code,
    };
    without_variables
        .strip_suffix(" do")
        .unwrap_or(without_variables)
        .trim()
        .to_string()
}

// The page the view is drawn on

/// The element a node of the view puts on the page, as selectors see it:
/// its tag and attributes. `None` for a node that puts none, such as text or
/// an `if`.
fn page_element(node: &Node) -> Option<(String, Vec<(String, String)>)> {
    match &node.kind {
        NodeKind::Element {
            tag, attributes, ..
        } => Some((
            tag.to_ascii_lowercase(),
            attributes
                .iter()
                .filter_map(|attribute| {
                    let value = attribute.value.clone().unwrap_or_default();
                    // What ERB writes can't be read until the page runs.
                    (!value.contains("<%")).then(|| (attribute.name.to_ascii_lowercase(), value))
                })
                .collect(),
        )),
        NodeKind::Output(_) | NodeKind::Block { .. } => {
            let call = node.helper()?;
            let look = call.spec()?.look;
            let tag = helper_tag(&call, look);
            (!tag.is_empty()).then(|| (tag, helper_attributes(&call, look)))
        }
        _ => None,
    }
}

/// Options a helper writes as the attributes of the same name.
const HTML_OPTIONS: &[&str] = &[
    "id",
    "class",
    "style",
    "type",
    "name",
    "value",
    "placeholder",
    "title",
    "rows",
    "cols",
    "min",
    "max",
    "step",
    "pattern",
    "multiple",
    "required",
    "disabled",
    "readonly",
    "checked",
    "autofocus",
    "for",
    "alt",
    "width",
    "height",
    "size",
    "role",
    "lang",
    "dir",
    "target",
    "rel",
];

/// The attributes of the element a helper writes, as far as the view tells
/// them: the options written as text, and those the helper adds itself.
fn helper_attributes(call: &HelperCall, look: Look) -> Vec<(String, String)> {
    let mut attributes = Vec::<(String, String)>::new();
    for argument in &call.arguments {
        let Some(key) = argument.key.as_deref() else {
            continue;
        };
        if !HTML_OPTIONS.contains(&key) {
            continue;
        }
        match argument.value.trim() {
            "true" => attributes.push((key.to_string(), String::new())),
            "false" | "nil" => {}
            value => {
                let (text, as_text) = argument_text(value);
                if as_text {
                    attributes.push((key.to_string(), text));
                }
            }
        }
    }
    let mut add = |name: &str, value: &str| {
        if !attributes.iter().any(|(existing, _)| existing == name) {
            attributes.push((name.to_string(), value.to_string()));
        }
    };
    let input_type = match call.name.trim_end_matches("_tag") {
        "text_field" => "text",
        "email_field" => "email",
        "password_field" => "password",
        "number_field" => "number",
        "telephone_field" | "phone_field" => "tel",
        "url_field" => "url",
        "search_field" => "search",
        "date_field" => "date",
        "datetime_field" | "datetime_local_field" => "datetime-local",
        "time_field" => "time",
        "color_field" => "color",
        "range_field" => "range",
        "file_field" => "file",
        "hidden_field" => "hidden",
        "check_box" | "checkbox" => "checkbox",
        "radio_button" => "radio",
        "submit" | "button" => "submit",
        _ => "",
    };
    if !input_type.is_empty() {
        add("type", input_type);
    }
    match look {
        // A link always has an `href`, which `:link` reads.
        Look::Link => add("href", "#"),
        Look::TextField | Look::TextArea | Look::Select | Look::CheckBox => {
            if let Some(field) = call.positional_code(0) {
                add(
                    "name",
                    field.trim_start_matches(':').trim_matches(['"', '\'']),
                );
            }
        }
        _ => {}
    }
    attributes
}

/// Adds the elements `nodes` put on the page to `tree`, in `parent`, and
/// notes each one's index by where its node starts.
fn add_page_elements(
    tree: &mut css::ElementTree,
    elements: &mut HashMap<usize, usize>,
    nodes: &[Node],
    parent: Option<usize>,
) {
    for node in nodes {
        match page_element(node) {
            Some((tag, attributes)) => {
                let index = tree.add(parent, &tag, attributes);
                elements.insert(node.range.start, index);
                add_page_elements(tree, elements, &node.children, Some(index));
            }
            None => {
                if matches!(node.kind, NodeKind::Text(_) | NodeKind::Output(_))
                    && let Some(parent) = parent
                {
                    tree.mark_text(parent);
                }
                // An `if` or an `each` puts its nodes where it is.
                add_page_elements(tree, elements, &node.children, parent);
            }
        }
    }
}

/// Whether `node` is the layout's `<%= yield %>`, where the view goes.
fn is_yield(node: &Node) -> bool {
    matches!(&node.kind, NodeKind::Output(ruby) if matches!(ruby.code.trim(), "yield" | "yield()"))
}

fn contains_yield(node: &Node) -> bool {
    is_yield(node) || node.children.iter().any(contains_yield)
}

/// Adds the layout's elements in `nodes` to `tree`, and the view's
/// `view_nodes` where the layout yields to it, keeping the elements around
/// the yield, outermost first, in `ancestors`.
fn add_layout_elements(
    tree: &mut css::ElementTree,
    layout_elements: &mut HashMap<usize, usize>,
    view_elements: &mut HashMap<usize, usize>,
    ancestors: &mut Vec<usize>,
    chain: &mut Vec<usize>,
    nodes: &[Node],
    view_nodes: &[Node],
) {
    for node in nodes {
        let parent = chain.last().copied();
        if is_yield(node) {
            add_page_elements(tree, view_elements, view_nodes, parent);
            *ancestors = chain.clone();
            continue;
        }
        match page_element(node) {
            Some((tag, attributes)) => {
                let index = tree.add(parent, &tag, attributes);
                layout_elements.insert(node.range.start, index);
                chain.push(index);
                add_layout_elements(
                    tree,
                    layout_elements,
                    view_elements,
                    ancestors,
                    chain,
                    &node.children,
                    view_nodes,
                );
                chain.pop();
            }
            None => {
                if matches!(node.kind, NodeKind::Text(_) | NodeKind::Output(_))
                    && let Some(parent) = parent
                {
                    tree.mark_text(parent);
                }
                add_layout_elements(
                    tree,
                    layout_elements,
                    view_elements,
                    ancestors,
                    chain,
                    &node.children,
                    view_nodes,
                );
            }
        }
    }
}

/// What the page's styles were computed for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PageKey {
    document: usize,
    styles: usize,
    width: f32,
    height: f32,
    dark: bool,
}

/// The computed styles of the view's elements, and of the layout's around
/// them.
struct ComputedPage {
    key: PageKey,
    styles: css::Styles,
    /// The element each node puts on the page, by where the node starts.
    elements: HashMap<usize, usize>,
    /// The element each of the layout's nodes puts on the page, by where the
    /// node starts in the layout.
    layout_elements: HashMap<usize, usize>,
    /// The layout's elements around the view, outermost first.
    ancestors: Vec<usize>,
    /// The style the view's top nodes take when it has no layout around it.
    root: css::ComputedStyle,
}

/// Where the nodes being drawn are.
#[derive(Clone, Copy)]
struct Flow<'a> {
    /// The style of the element they're in, which their text takes and
    /// whose display lays them out.
    parent: &'a css::ComputedStyle,
    /// The width they're laid out in, which percentages are of.
    width: f32,
}

/// What an element shows other than the nodes in it.
enum Control {
    /// A text field, a text area or a select, showing `text` in `lines`.
    Field {
        text: String,
        placeholder: bool,
        lines: usize,
        chevron: bool,
    },
    Check {
        round: bool,
        checked: bool,
    },
    /// A button, labeled `text`, or by its nodes when `None`.
    Button(Option<String>),
    /// An image or other media, named by `text`.
    Image(String),
    /// Text a helper writes, such as a link's.
    Text(String),
}

fn field_control(
    value: Option<String>,
    placeholder: Option<String>,
    lines: usize,
    chevron: bool,
) -> Control {
    match value.filter(|value| !value.is_empty()) {
        Some(text) => Control::Field {
            text,
            placeholder: false,
            lines,
            chevron,
        },
        None => Control::Field {
            text: placeholder.unwrap_or_default(),
            placeholder: true,
            lines,
            chevron,
        },
    }
}

/// The lines a text area shows, as its `rows` asks.
fn text_area_lines(rows: Option<String>) -> usize {
    rows.and_then(|rows| rows.trim().parse::<usize>().ok())
        .unwrap_or(2)
        .clamp(1, 20)
}

fn text_of(node: &Node) -> Option<String> {
    match &node.kind {
        NodeKind::Text(text) => Some(text.clone()),
        _ => None,
    }
}

/// The control or text the node's element shows: a form control's, an
/// image's, or what a helper writes.
fn control_of(node: &Node) -> Option<Control> {
    match &node.kind {
        NodeKind::Element { .. } => {
            let tag = node.tag()?;
            let attribute = |name: &str| {
                node.attribute(name)
                    .map(|attribute| attribute.value.clone().unwrap_or_default())
            };
            match tag.as_str() {
                "input" => {
                    let kind = attribute("type").unwrap_or_default().to_ascii_lowercase();
                    Some(match kind.as_str() {
                        "checkbox" | "radio" => Control::Check {
                            round: kind == "radio",
                            checked: attribute("checked").is_some(),
                        },
                        "submit" | "reset" | "button" => Control::Button(Some(
                            attribute("value")
                                .filter(|value| !value.is_empty())
                                .unwrap_or_else(|| match kind.as_str() {
                                    "reset" => "Reset".to_string(),
                                    "button" => String::new(),
                                    _ => "Submit".to_string(),
                                }),
                        )),
                        "image" => Control::Image(attribute("alt").unwrap_or_default()),
                        _ => field_control(attribute("value"), attribute("placeholder"), 1, false),
                    })
                }
                "textarea" => Some(field_control(
                    node.children.iter().find_map(text_of),
                    attribute("placeholder"),
                    text_area_lines(attribute("rows")),
                    false,
                )),
                "select" => {
                    let first = node
                        .children
                        .iter()
                        .find(|child| child.tag().as_deref() == Some("option"))
                        .and_then(|option| option.children.iter().find_map(text_of));
                    Some(field_control(first, None, 1, true))
                }
                "img" | "svg" | "video" | "picture" | "canvas" | "iframe" | "object" | "embed" => {
                    Some(Control::Image(
                        attribute("alt")
                            .filter(|alt| !alt.is_empty())
                            .or_else(|| attribute("src"))
                            .unwrap_or(tag),
                    ))
                }
                _ => None,
            }
        }
        NodeKind::Output(_) => {
            let call = node.helper()?;
            let look = call.spec()?.look;
            let field = || {
                call.positional_code(0)
                    .map(|field| humanize(field.trim_start_matches(':').trim_matches(['"', '\''])))
                    .unwrap_or_default()
            };
            let keyword_text = |key: &str| {
                call.keyword(key)
                    .map(|argument| argument_text(&argument.value))
                    .filter(|(_, as_text)| *as_text)
                    .map(|(text, _)| text)
            };
            match look {
                Look::Link => {
                    let text = if call.name == "mail_to" {
                        call.string(1).or_else(|| call.string(0))
                    } else {
                        call.string(0)
                    };
                    Some(Control::Text(
                        text.or_else(|| call.positional_code(0).map(str::to_string))
                            .unwrap_or_else(|| call.name.clone()),
                    ))
                }
                Look::Button => Some(Control::Button(Some(
                    call.string(0).unwrap_or_else(|| "Submit".to_string()),
                ))),
                Look::TextField => Some(field_control(
                    None,
                    keyword_text("placeholder").or_else(|| Some(field())),
                    1,
                    false,
                )),
                Look::TextArea => Some(field_control(
                    None,
                    keyword_text("placeholder").or_else(|| Some(field())),
                    text_area_lines(keyword_text("rows")),
                    false,
                )),
                Look::Select => Some(field_control(Some(field()), None, 1, true)),
                Look::CheckBox => Some(Control::Check {
                    round: call.name.starts_with("radio_button"),
                    checked: call
                        .keyword("checked")
                        .is_some_and(|argument| argument.value.trim() == "true"),
                }),
                Look::Label => Some(Control::Text(call.string(1).unwrap_or_else(field))),
                Look::Image => {
                    Some(Control::Image(call.string(0).unwrap_or_else(|| {
                        call.positional_code(0).unwrap_or_default().to_string()
                    })))
                }
                // `content_tag :p, "Text"`
                Look::Container => call.string(1).map(Control::Text),
                Look::Render => None,
            }
        }
        _ => None,
    }
}

fn transform_text(text: &str, transform: css::TextTransform) -> String {
    match transform {
        css::TextTransform::None => text.to_string(),
        css::TextTransform::Uppercase => text.to_uppercase(),
        css::TextTransform::Lowercase => text.to_lowercase(),
        css::TextTransform::Capitalize => text
            .split(' ')
            .map(|word| {
                let mut characters = word.chars();
                match characters.next() {
                    Some(first) => first.to_uppercase().chain(characters).collect(),
                    None => String::new(),
                }
            })
            .collect::<Vec<String>>()
            .join(" "),
    }
}

fn alphabetic(ordinal: usize) -> String {
    let mut number = ordinal.max(1);
    let mut letters = Vec::new();
    while number > 0 {
        number -= 1;
        letters.push(char::from(b'a' + (number % 26) as u8));
        number /= 26;
    }
    letters.iter().rev().collect()
}

fn roman(ordinal: usize) -> String {
    const NUMERALS: &[(usize, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut number = ordinal.clamp(1, 3999);
    let mut numeral = String::new();
    for (value, letters) in NUMERALS {
        while number >= *value {
            numeral.push_str(letters);
            number -= value;
        }
    }
    numeral
}

/// The marker a list item shows before it, as its `list-style-type` draws
/// it, for the `ordinal`th item of its list.
fn list_marker(style: &css::ComputedStyle, ordinal: usize) -> Option<String> {
    if style.display != css::Display::ListItem {
        return None;
    }
    Some(match style.list_style_type.as_str() {
        "none" => return None,
        "circle" => "◦".to_string(),
        "square" => "▪".to_string(),
        "decimal" => format!("{ordinal}."),
        "decimal-leading-zero" => format!("{ordinal:02}."),
        "lower-alpha" | "lower-latin" => format!("{}.", alphabetic(ordinal)),
        "upper-alpha" | "upper-latin" => format!("{}.", alphabetic(ordinal).to_uppercase()),
        "lower-roman" => format!("{}.", roman(ordinal)),
        "upper-roman" => format!("{}.", roman(ordinal).to_uppercase()),
        _ => "•".to_string(),
    })
}

/// A length as GPUI lays it out. A percentage stays one, so the box it's of
/// decides it; a length mixing both is taken of `basis`.
fn definite(length: &css::Length, basis: f32) -> DefiniteLength {
    match length {
        css::Length::Linear { pixels, percent } if *pixels == 0. && *percent != 0. => {
            relative(percent / 100.)
        }
        _ => px(length.resolve(basis)).into(),
    }
}

/// A size or margin as GPUI lays it out, or `None` for one that depends on
/// the content, which GPUI works out by itself.
fn dimension_length(dimension: &css::Dimension, basis: f32) -> Option<gpui::Length> {
    match dimension {
        css::Dimension::Auto => Some(gpui::Length::Auto),
        css::Dimension::Length(length) => Some(definite(length, basis).into()),
        css::Dimension::Content => None,
    }
}

/// The width and height of an element's borders and padding together.
fn frame_size(style: &css::ComputedStyle, basis: f32) -> (f32, f32) {
    let padding = &style.padding;
    let border = &style.border;
    (
        border.left.width
            + border.right.width
            + padding.left.resolve(basis)
            + padding.right.resolve(basis),
        border.top.width
            + border.bottom.width
            + padding.top.resolve(basis)
            + padding.bottom.resolve(basis),
    )
}

/// The width an element lays its content out in, when it's laid out in a
/// box `available` pixels wide.
fn content_width(style: &css::ComputedStyle, available: f32) -> f32 {
    let (frame, _) = frame_size(style, available);
    let margin = |margin: &css::Dimension| match margin {
        css::Dimension::Length(length) => length.resolve(available),
        _ => 0.,
    };
    let outer = |length: &css::Length| {
        let length = length.resolve(available);
        if style.border_box {
            length
        } else {
            length + frame
        }
    };
    let width = match &style.width {
        css::Dimension::Length(width) => outer(width),
        _ => available - margin(&style.margin.left) - margin(&style.margin.right),
    };
    let width = match &style.max_width {
        Some(max_width) => width.min(outer(max_width)),
        None => width,
    };
    (width - frame).max(0.)
}

/// How a grid's columns are drawn: GPUI's grids have only columns of the
/// same width, so a grid of others is drawn as the nearest.
#[derive(Clone, Copy)]
enum GridPlan {
    /// `1fr <width> 1fr`, as a page centers its content in a column, with
    /// the items in the middle unless they span every column.
    Centered(f32),
    Columns(u16),
}

fn grid_plan(style: &css::ComputedStyle, width: f32) -> GridPlan {
    let stretches = |track: &css::Track| {
        matches!(
            track,
            css::Track::Flex(_) | css::Track::FlexAtLeast(..) | css::Track::Auto
        )
    };
    if let [first, css::Track::Fixed(middle), last] = style.grid_template_columns.as_slice()
        && stretches(first)
        && stretches(last)
    {
        return GridPlan::Centered(middle.resolve(width));
    }
    let gap = style
        .column_gap
        .as_ref()
        .map_or(0., |gap| gap.resolve(width));
    let columns = style
        .grid_template_columns
        .iter()
        .map(|track| match track {
            css::Track::AutoRepeat(least) => {
                let least = least.resolve(width).max(1.);
                ((width + gap) / (least + gap)).floor().max(1.) as usize
            }
            _ => 1,
        })
        .sum::<usize>()
        .clamp(1, 24);
    GridPlan::Columns(u16::try_from(columns).unwrap_or(1))
}

/// Whether a grid item spans every column, as `grid-column: 1 / -1` does.
fn spans_every_column(style: &css::ComputedStyle) -> bool {
    match (style.grid_column_start, style.grid_column_end) {
        (_, css::GridLine::Line(-1)) => true,
        (css::GridLine::Span(span), _) | (_, css::GridLine::Span(span)) => span >= 3,
        _ => false,
    }
}

/// `item` placed in a grid of `columns` as its style places it.
fn place_in_grid(item: Div, style: Option<&css::ComputedStyle>, columns: u16) -> Div {
    let Some(style) = style else {
        return item;
    };
    let line = |line: i32| i16::try_from(line).ok();
    match (style.grid_column_start, style.grid_column_end) {
        (_, css::GridLine::Line(-1)) => item.col_span_full(),
        (css::GridLine::Span(span), _) | (_, css::GridLine::Span(span)) => {
            item.col_span(u16::try_from(span).unwrap_or(1).min(columns))
        }
        (css::GridLine::Line(start), css::GridLine::Line(end)) if start > 0 && end > start => {
            match (line(start), line(end)) {
                (Some(start), Some(end)) => item.col_start(start).col_end(end),
                _ => item,
            }
        }
        (css::GridLine::Line(start), _) if start > 0 => match line(start) {
            Some(start) => item.col_start(start),
            None => item,
        },
        _ => item,
    }
}

fn content_alignment(alignment: css::Alignment) -> Option<gpui::AlignContent> {
    Some(match alignment {
        css::Alignment::Start => gpui::AlignContent::FlexStart,
        css::Alignment::End => gpui::AlignContent::FlexEnd,
        css::Alignment::Center => gpui::AlignContent::Center,
        css::Alignment::Stretch => gpui::AlignContent::Stretch,
        css::Alignment::SpaceBetween => gpui::AlignContent::SpaceBetween,
        css::Alignment::SpaceAround => gpui::AlignContent::SpaceAround,
        css::Alignment::SpaceEvenly => gpui::AlignContent::SpaceEvenly,
        css::Alignment::Auto | css::Alignment::Normal | css::Alignment::Baseline => return None,
    })
}

fn item_alignment(alignment: css::Alignment) -> Option<gpui::AlignItems> {
    Some(match alignment {
        css::Alignment::Start => gpui::AlignItems::FlexStart,
        css::Alignment::End => gpui::AlignItems::FlexEnd,
        css::Alignment::Center => gpui::AlignItems::Center,
        css::Alignment::Baseline => gpui::AlignItems::Baseline,
        css::Alignment::Stretch => gpui::AlignItems::Stretch,
        _ => return None,
    })
}

/// `element` as a line box: its items side by side, wrapping, a space apart,
/// as text and inline elements run in a line.
fn inline_row(style: &css::ComputedStyle, element: Div) -> Div {
    let element = element
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        // The view's text is read without the spaces around it, which
        // would part it from the elements beside it.
        .gap_x(px(style.font_size * 0.25));
    match style.text_align {
        css::TextAlign::Center => element.justify_center(),
        css::TextAlign::Right => element.justify_end(),
        _ => element,
    }
}

/// `element` laying out its content as an element styled `style` does, in
/// a content box `width` pixels wide: one under another, as flex items, in
/// a grid, or in a line.
fn layout_box(style: &css::ComputedStyle, width: f32, element: Div) -> Div {
    let gap = |gap: &Option<css::Length>| gap.as_ref().map(|gap| definite(gap, width));
    let mut element = match style.display {
        css::Display::Flex | css::Display::InlineFlex => {
            let mut element = element.flex();
            let target = element.style();
            target.flex_direction = Some(match style.flex_direction {
                css::FlexDirection::Row => gpui::FlexDirection::Row,
                css::FlexDirection::RowReverse => gpui::FlexDirection::RowReverse,
                css::FlexDirection::Column => gpui::FlexDirection::Column,
                css::FlexDirection::ColumnReverse => gpui::FlexDirection::ColumnReverse,
            });
            target.flex_wrap = Some(match style.flex_wrap {
                css::FlexWrap::NoWrap => gpui::FlexWrap::NoWrap,
                css::FlexWrap::Wrap => gpui::FlexWrap::Wrap,
                css::FlexWrap::WrapReverse => gpui::FlexWrap::WrapReverse,
            });
            target.justify_content = content_alignment(style.justify_content);
            target.align_content = content_alignment(style.align_content);
            target.align_items = item_alignment(style.align_items);
            element
        }
        css::Display::Grid | css::Display::InlineGrid => match grid_plan(style, width) {
            GridPlan::Centered(_) => element.flex().flex_col(),
            GridPlan::Columns(columns) => element.grid().grid_cols(columns),
        },
        css::Display::TableRow => element.flex().flex_row(),
        css::Display::Inline => return inline_row(style, element),
        _ => return element.block(),
    };
    let target = element.style();
    target.gap.width = gap(&style.column_gap);
    target.gap.height = gap(&style.row_gap);
    element
}

/// A property of the selected node, as the inspector shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Property {
    label: SharedString,
    /// The heading the inspector lists it under.
    group: &'static str,
    kind: Kind,
    target: PropertyTarget,
    /// What it's set to: for a boolean attribute of an element, `true` when
    /// it's there.
    value: String,
    /// Whether the value is a Ruby string shown as its text.
    as_text: bool,
}

impl Property {
    /// Whether the inspector shows it as a check box: an option that's on
    /// or off, and not set to Ruby that decides.
    fn is_flag(&self) -> bool {
        self.kind == Kind::Flag && matches!(self.value.as_str(), "" | "true" | "false")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PropertyTarget {
    Attribute(String),
    Text,
    Argument(ArgumentSlot),
    Ruby,
    /// A CSS property of the node's style.
    Style(String),
    /// The element's tag, such as a heading's level.
    Tag,
}

/// The inspector's description of a node.
struct Description {
    title: String,
    subtitle: &'static str,
    properties: Vec<Property>,
}

/// The attributes every element takes, under their headings.
const ATTRIBUTE_GROUPS: &[(&str, &[Def])] = &[
    (DATA_GROUP, catalog::HOTWIRE_ATTRIBUTES),
    ("Accessibility", catalog::ACCESSIBILITY_ATTRIBUTES),
    ("Global", catalog::GLOBAL_ATTRIBUTES),
];

/// Where the inspector shows a group: what a node shows and is first, then
/// where it links and what it takes, then how Turbo and Stimulus drive it,
/// and what's set least often last. The Style tab's groups are on their own
/// tab.
fn group_rank(group: &str) -> usize {
    match group {
        CONTENT_GROUP | "Arguments" => 0,
        OPTIONS_GROUP => 1,
        "Identity" => 2,
        "Link and Source" => 3,
        "Form" => 4,
        "Media" | "Table and List" => 5,
        "Behavior" => 6,
        DATA_GROUP => 7,
        "Accessibility" => 8,
        group if STYLE_GROUPS.contains(&group) => 9,
        _ => 10,
    }
}

/// The group of every `data-*` attribute: the ones Stimulus and Turbo
/// read, and any others a node has, where one of any name is added.
const DATA_GROUP: &str = "Data";

/// The widths the canvas lays the page out at: none fits it to the canvas.
/// Tailwind's breakpoints, which its `sm:` to `2xl:` classes start at.
const DEVICES: &[(&str, Option<u32>)] = &[
    ("Fit", None),
    ("sm", Some(640)),
    ("md", Some(768)),
    ("lg", Some(1024)),
    ("xl", Some(1280)),
    ("2xl", Some(1536)),
];

/// Whether a component just added fills `property` in with a value to
/// replace: an argument or the text, or the attribute that says where an
/// element goes or what it shows.
fn is_placeholder(property: &Property) -> bool {
    if property.value.is_empty() || property.is_flag() {
        return false;
    }
    match &property.target {
        PropertyTarget::Argument(ArgumentSlot::Positional(_)) | PropertyTarget::Text => true,
        PropertyTarget::Attribute(name) => {
            matches!(name.as_str(), "href" | "src" | "alt" | "action")
        }
        _ => false,
    }
}

/// A value the inspector offers for a property from what the app has.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    /// Text, such as a partial's name, quoted when it's a Ruby argument.
    Text(String),
    /// Ruby, such as a route helper, put in ERB when it's an attribute.
    Ruby(String),
}

/// How `choice` is written in the field of the property `target`, as the
/// picker would write it.
fn choice_text(target: &PropertyTarget, choice: &Choice) -> Option<String> {
    match (target, choice) {
        (PropertyTarget::Argument(_), Choice::Text(value)) => Some(ruby_string(value)),
        (PropertyTarget::Argument(_), Choice::Ruby(code)) => Some(code.clone()),
        (PropertyTarget::Attribute(_), Choice::Text(value)) => Some(value.clone()),
        (PropertyTarget::Attribute(_), Choice::Ruby(code)) => Some(format!("<%= {code} %>")),
        _ => None,
    }
}

/// What the property being typed in can be completed with: the values its
/// pickers offer.
#[derive(Default)]
struct PropertySuggestions {
    values: Vec<String>,
    /// Whether each word typed is a value of its own, as a class list's
    /// names are, rather than the whole field being one.
    per_word: bool,
}

/// Offers the property field's suggestions in the editor's completion menu,
/// as code completes in a buffer.
struct PropertyCompletions(Rc<RefCell<PropertySuggestions>>);

impl CompletionProvider for PropertyCompletions {
    fn completions(
        &self,
        buffer: &Entity<Buffer>,
        buffer_position: language::Anchor,
        _trigger: editor::CompletionContext,
        _window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Task<Result<Vec<CompletionResponse>>> {
        let suggestions = self.0.borrow();
        let buffer = buffer.read(cx);
        let position = buffer_position.to_offset(buffer);
        let replaced = if suggestions.per_word {
            let typed = buffer
                .reversed_chars_at(buffer_position)
                .take_while(|character| !character.is_whitespace())
                .map(char::len_utf8)
                .sum::<usize>();
            position.saturating_sub(typed)..position
        } else {
            0..buffer.len()
        };
        let replace_range = buffer.anchor_before(replaced.start)..buffer.anchor_after(replaced.end);
        let completions = suggestions
            .values
            .iter()
            .map(|value| Completion {
                replace_range: replace_range.clone(),
                label: language::CodeLabel::plain(value.clone(), None),
                new_text: value.clone(),
                documentation: None,
                source: CompletionSource::Custom,
                icon_path: None,
                icon_color: None,
                match_start: None,
                snippet_deduplication_key: None,
                insert_text_mode: None,
                confirm: None,
                group: None,
            })
            .collect();
        Task::ready(Ok(vec![CompletionResponse {
            completions,
            display_options: CompletionDisplayOptions::default(),
            is_incomplete: false,
        }]))
    }

    fn is_completion_trigger(
        &self,
        _buffer: &Entity<Buffer>,
        _position: language::Anchor,
        text: &str,
        _trigger_in_words: bool,
        _cx: &mut Context<Editor>,
    ) -> bool {
        !self.0.borrow().values.is_empty()
            && text
                .chars()
                .last()
                .is_some_and(|character| !character.is_whitespace())
    }
}

fn is_data_attribute(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("data-")
}

/// The attribute named by what's typed in the Data group's add row: `confirm`
/// and `data-confirm` both name `data-confirm`. Spaces and underscores
/// become dashes, as attribute names have neither.
fn data_attribute_name(typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches(':').trim_matches('"');
    let name = typed
        .strip_prefix("data-")
        .unwrap_or(typed)
        .split(|character: char| character.is_whitespace() || character == '_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    (!name.is_empty()).then(|| format!("data-{name}"))
}

/// What names and styles an element, listed first. Its CSS is set with
/// classes from the app's stylesheets; `style` is a single row for what's
/// left.
const IDENTITY: &[Def] = &[
    Def {
        name: "id",
        kind: Kind::Text,
    },
    Def {
        name: "class",
        kind: Kind::Text,
    },
    Def {
        name: "style",
        kind: Kind::Text,
    },
];

/// The attributes an element of `tag` can take, under their headings: its
/// own first, then the ones every element takes.
fn attribute_defs(tag: &str) -> Vec<(&'static str, &'static [Def])> {
    let mut groups = vec![
        ("Properties", IDENTITY),
        ("Properties", catalog::tag_attributes(tag)),
    ];
    groups.extend(ATTRIBUTE_GROUPS.iter().copied());
    groups
}

fn describe(node: &Node) -> Description {
    let mut description = describe_properties(node);
    // A style the inspector can read is shown property by property, in a
    // group of its own; one with ERB or Ruby in it stays a single row.
    if let Some(styling) = styling(node).filter(|styling| styling.editable) {
        description.properties.retain(|property| {
            !matches!(
                &property.target,
                PropertyTarget::Attribute(name)
                    | PropertyTarget::Argument(ArgumentSlot::Keyword(name))
                    if name == "style"
            )
        });
        description.properties.extend(style_properties(&styling));
    }
    for property in &mut description.properties {
        property.group = property_group(property);
    }
    // A stable sort, so each group keeps its own order.
    description
        .properties
        .sort_by_key(|property| group_rank(property.group));
    description
}

/// The group the Properties tab lists `property` in, by what it's for.
fn property_group(property: &Property) -> &'static str {
    match &property.target {
        PropertyTarget::Tag | PropertyTarget::Text | PropertyTarget::Ruby => CONTENT_GROUP,
        PropertyTarget::Argument(ArgumentSlot::Positional(_)) => "Arguments",
        PropertyTarget::Style(_) => property.group,
        PropertyTarget::Attribute(name) => attribute_group(name),
        // A helper's own options stay together; the HTML attributes it
        // takes among them go where an element's would.
        PropertyTarget::Argument(ArgumentSlot::Keyword(name)) => {
            let identity = IDENTITY.iter().any(|def| def.name == name);
            if property.group == OPTIONS_GROUP && !identity && !is_data_attribute(name) {
                OPTIONS_GROUP
            } else {
                attribute_group(name)
            }
        }
    }
}

/// A popup builder for a `PopoverMenu` of the designer's, which notes the
/// popup it opens so that a press outside it only closes it.
fn dismissed_alone<M: ManagedView>(
    designer: WeakEntity<ErbDesigner>,
    build: impl Fn(&mut Window, &mut App) -> Option<Entity<M>> + 'static,
) -> impl Fn(&mut Window, &mut App) -> Option<Entity<M>> + 'static {
    move |window, cx| {
        let popup = build(window, cx)?;
        let weak_popup = popup.downgrade();
        designer
            .update(cx, |designer, _| {
                designer.open_popup = Some(Box::new(move |cx| {
                    weak_popup.update(cx, |_, cx| cx.emit(DismissEvent)).is_ok()
                }));
            })
            .log_err();
        Some(popup)
    }
}

const BOOLEAN_VALUES: &[&str] = &["true", "false"];

/// How the Stimulus attributes of `node` are written: as attributes of an
/// element, or as options of a helper that takes its tag's attributes.
fn stimulus_target(node: &Node, name: &str) -> Option<PropertyTarget> {
    match &node.kind {
        NodeKind::Element { .. } => Some(PropertyTarget::Attribute(name.to_string())),
        _ => node
            .helper()
            .filter(|call| catalog::helper_takes_attributes(&call.name))
            .map(|_| PropertyTarget::Argument(ArgumentSlot::Keyword(name.to_string()))),
    }
}

/// The value `node` gives the attribute `name`, written either way.
fn stimulus_value(node: &Node, name: &str) -> String {
    match &node.kind {
        NodeKind::Element { .. } => node
            .attribute(name)
            .and_then(|attribute| attribute.value.clone())
            .unwrap_or_default(),
        _ => node
            .helper()
            .and_then(|call| {
                call.keyword(name)
                    .map(|argument| argument_text(&argument.value).0)
            })
            .unwrap_or_default(),
    }
}

/// The Stimulus controllers `node`'s `data-controller` names.
fn stimulus_controllers_of(node: &Node) -> Vec<String> {
    stimulus_value(node, "data-controller")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// The controllers whose element `ancestry`'s last node is in or is, the
/// nearest first: the ones its targets and actions can name.
fn stimulus_scope(ancestry: &[&Node]) -> Vec<String> {
    let mut scope = Vec::new();
    for node in ancestry.iter().rev() {
        for controller in stimulus_controllers_of(node) {
            if !scope.contains(&controller) {
                scope.push(controller);
            }
        }
    }
    scope
}

/// Lists, after `data-action`, the attributes the Stimulus controllers
/// around the last node of `ancestry` read: a target of each controller
/// it's in, and the values, classes and outlets of the ones it has.
fn add_stimulus_properties(
    description: &mut Description,
    ancestry: &[&Node],
    facts: &ProjectFacts,
) {
    let Some(node) = ancestry.last() else {
        return;
    };
    let own = stimulus_controllers_of(node);
    let mut properties = Vec::new();
    let mut add = |name: String, kind: Kind| {
        if let Some(target) = stimulus_target(node, &name) {
            properties.push(Property {
                label: name.clone().into(),
                group: DATA_GROUP,
                kind,
                value: stimulus_value(node, &name),
                target,
                as_text: true,
            });
        }
    };
    // Any controller around it can name it a target, even one whose file
    // isn't in the app, such as one from a package.
    for identifier in stimulus_scope(ancestry) {
        add(format!("data-{identifier}-target"), Kind::Text);
        let Some(controller) = facts.stimulus_controller(&identifier) else {
            continue;
        };
        if !own.contains(&identifier) {
            continue;
        }
        for (value, kind) in &controller.values {
            let kind = if kind == "Boolean" {
                Kind::Choice(BOOLEAN_VALUES)
            } else {
                Kind::Text
            };
            add(
                format!("data-{identifier}-{}-value", dasherize(value)),
                kind,
            );
        }
        for class in &controller.classes {
            add(
                format!("data-{identifier}-{}-class", dasherize(class)),
                Kind::Text,
            );
        }
        for outlet in &controller.outlets {
            add(format!("data-{identifier}-{outlet}-outlet"), Kind::Text);
        }
    }
    for identifier in stimulus_action_controllers(&stimulus_value(node, "data-action")) {
        let Some(controller) = facts.stimulus_controller(&identifier) else {
            continue;
        };
        for param in &controller.params {
            add(
                format!("data-{identifier}-{}-param", dasherize(param)),
                Kind::Text,
            );
        }
    }
    if properties.is_empty() {
        return;
    }
    description.properties.retain(|existing| {
        !properties
            .iter()
            .any(|property| property.target == existing.target)
    });
    let at = description
        .properties
        .iter()
        .position(|property| property.label.as_ref() == "data-action")
        .map(|index| index + 1)
        .or_else(|| {
            description
                .properties
                .iter()
                .position(|property| property.group == DATA_GROUP)
        })
        .unwrap_or(description.properties.len());
    description.properties.splice(at..at, properties);
}

/// The controllers the descriptors of a `data-action` call, in order:
/// `search` for `keydown.enter->search#submit:prevent`.
fn stimulus_action_controllers(action: &str) -> Vec<String> {
    let mut controllers = Vec::new();
    for descriptor in action.split_whitespace() {
        let call = descriptor
            .rsplit_once("->")
            .map_or(descriptor, |(_, call)| call);
        if let Some((identifier, _)) = call.split_once('#')
            && !identifier.is_empty()
            && !controllers.iter().any(|known| known == identifier)
        {
            controllers.push(identifier.to_string());
        }
    }
    controllers
}

/// `camelCase` as Stimulus writes it in an attribute: `camel-case`.
fn dasherize(name: &str) -> String {
    let mut dashed = String::new();
    for character in name.chars() {
        if character.is_uppercase() {
            dashed.push('-');
            dashed.extend(character.to_lowercase());
        } else {
            dashed.push(character);
        }
    }
    dashed
}

/// The `data-action` descriptors that call `controller`'s actions from an
/// element `tag`: Stimulus's default event for it, or a click.
fn stimulus_actions(tag: &str, controller: &StimulusController) -> Vec<String> {
    let default_event = matches!(
        tag,
        "a" | "button" | "form" | "input" | "select" | "textarea" | "details"
    );
    controller
        .actions
        .iter()
        .map(|action| {
            if default_event {
                format!("{}#{action}", controller.identifier)
            } else {
                format!("click->{}#{action}", controller.identifier)
            }
        })
        .collect()
}

/// The group of the Properties tab an HTML attribute named `name` is in.
fn attribute_group(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    if is_data_attribute(&name) {
        return DATA_GROUP;
    }
    if name.starts_with("aria-") || name == "role" {
        return "Accessibility";
    }
    match name.as_str() {
        // A `<meta>`'s content goes with its name.
        "id" | "class" | "style" | "name" | "title" | "lang" | "dir" | "translate" | "slot"
        | "content" | "charset" | "http-equiv" => "Identity",
        "colspan" | "rowspan" | "headers" | "scope" | "abbr" | "span" | "reversed" | "start" => {
            "Table and List"
        }
        "href" | "src" | "srcset" | "sizes" | "target" | "rel" | "download" | "hreflang"
        | "ping" | "referrerpolicy" | "action" | "method" | "enctype" | "formaction"
        | "formmethod" | "formenctype" | "formtarget" | "formnovalidate" | "poster" | "cite"
        | "data" | "media" | "as" | "integrity" => "Link and Source",
        "type" | "value" | "placeholder" | "required" | "disabled" | "readonly" | "checked"
        | "selected" | "multiple" | "min" | "max" | "step" | "minlength" | "maxlength"
        | "pattern" | "autocomplete" | "for" | "form" | "accept" | "accept-charset"
        | "novalidate" | "rows" | "cols" | "wrap" | "list" | "label" | "size" | "dirname"
        | "capture" | "high" | "low" | "optimum" | "datetime" => "Form",
        "width" | "height" | "alt" | "loading" | "decoding" | "autoplay" | "controls" | "loop"
        | "muted" | "preload" | "playsinline" | "crossorigin" | "fetchpriority" | "usemap"
        | "ismap" | "srcdoc" | "allow" | "allowfullscreen" | "sandbox" | "kind" | "srclang"
        | "default" => "Media",
        "hidden"
        | "tabindex"
        | "accesskey"
        | "contenteditable"
        | "draggable"
        | "spellcheck"
        | "inert"
        | "popover"
        | "popovertarget"
        | "popovertargetaction"
        | "autofocus"
        | "inputmode"
        | "enterkeyhint"
        | "autocapitalize"
        | "open"
        | "async"
        | "defer"
        | "nomodule"
        | "blocking"
        | "nonce" => "Behavior",
        _ => "Other Attributes",
    }
}

/// The Properties tab's group of what an element shows: its text, a
/// heading's level, or the Ruby of an ERB tag.
const CONTENT_GROUP: &str = "Content";

/// The group of a helper's own options, such as `link_to`'s `method`.
const OPTIONS_GROUP: &str = "Options";

fn describe_properties(node: &Node) -> Description {
    match &node.kind {
        NodeKind::Element {
            tag, attributes, ..
        } => {
            let tag_name = tag.to_ascii_lowercase();
            let mut properties = Vec::new();
            if HEADINGS.contains(&tag_name.as_str()) {
                properties.push(Property {
                    label: "Level".into(),
                    group: "Properties",
                    kind: Kind::Choice(HEADINGS),
                    target: PropertyTarget::Tag,
                    value: tag_name.clone(),
                    as_text: true,
                });
            }
            let holds_text = match node.children.as_slice() {
                [child] => matches!(child.kind, NodeKind::Text(_)),
                [] => node.inner.is_some(),
                _ => false,
            };
            if holds_text {
                properties.push(Property {
                    label: "Text".into(),
                    group: "Properties",
                    kind: Kind::Text,
                    target: PropertyTarget::Text,
                    value: match node.children.first().map(|child| &child.kind) {
                        Some(NodeKind::Text(text)) => text.clone(),
                        _ => String::new(),
                    },
                    as_text: true,
                });
            }
            let groups = attribute_defs(&tag_name);
            let listed = |name: &str| {
                groups
                    .iter()
                    .any(|(_, defs)| defs.iter().any(|def| def.name.eq_ignore_ascii_case(name)))
            };
            let attribute = |def: &Def, group: &'static str| {
                let existing = node.attribute(def.name);
                let value = if def.kind == Kind::Flag {
                    existing.map(|_| "true".to_string()).unwrap_or_default()
                } else {
                    existing
                        .and_then(|attribute| attribute.value.clone())
                        .unwrap_or_default()
                };
                Property {
                    label: def.name.into(),
                    group,
                    kind: def.kind,
                    target: PropertyTarget::Attribute(def.name.to_string()),
                    value,
                    as_text: true,
                }
            };
            let mut seen = Vec::<&str>::new();
            let (own, shared) = groups.split_at(2);
            for (group, defs) in own {
                for def in defs.iter() {
                    if !seen.contains(&def.name) {
                        seen.push(def.name);
                        properties.push(attribute(def, group));
                    }
                }
            }
            // The attributes it has that aren't listed come after its own,
            // and its `data-*` ones after the listed data attributes.
            let unlisted = attributes
                .iter()
                .filter(|existing| !existing.name.is_empty() && !listed(&existing.name))
                .map(|existing| Property {
                    label: existing.name.clone().into(),
                    group: if is_data_attribute(&existing.name) {
                        DATA_GROUP
                    } else {
                        "Properties"
                    },
                    kind: Kind::Text,
                    target: PropertyTarget::Attribute(existing.name.clone()),
                    value: existing.value.clone().unwrap_or_default(),
                    as_text: true,
                })
                .collect::<Vec<_>>();
            let (data, others): (Vec<_>, Vec<_>) = unlisted
                .into_iter()
                .partition(|property| property.group == DATA_GROUP);
            properties.extend(others);
            for (group, defs) in shared {
                for def in defs.iter() {
                    if !seen.contains(&def.name) {
                        seen.push(def.name);
                        properties.push(attribute(def, group));
                    }
                }
            }
            properties.extend(data);
            Description {
                title: format!("<{}>", tag.to_ascii_lowercase()),
                subtitle: "HTML element",
                properties,
            }
        }
        NodeKind::Text(text) => Description {
            title: "Text".to_string(),
            subtitle: "Text",
            properties: vec![Property {
                label: "Text".into(),
                group: "Properties",
                kind: Kind::Text,
                target: PropertyTarget::Text,
                value: text.clone(),
                as_text: true,
            }],
        },
        NodeKind::Comment(_) => Description {
            title: "Comment".to_string(),
            subtitle: "Comment",
            properties: Vec::new(),
        },
        NodeKind::Output(ruby)
        | NodeKind::Code(ruby)
        | NodeKind::Block { ruby, .. }
        | NodeKind::Branch(ruby) => {
            if let Some(call) = node.helper()
                && let Some(spec) = call.spec()
            {
                let positional = call.positional().collect::<Vec<_>>();
                let mut properties = Vec::new();
                let count = spec.arguments.len().max(positional.len());
                for index in 0..count {
                    let label = spec
                        .arguments
                        .get(index)
                        .map(|label| SharedString::from(*label))
                        .unwrap_or_else(|| format!("Argument {}", index + 1).into());
                    let (value, as_text) = match positional.get(index) {
                        Some(argument) => argument_text(&argument.value),
                        None => (String::new(), TEXT_ARGUMENTS.contains(&label.as_ref())),
                    };
                    properties.push(Property {
                        label,
                        group: "Arguments",
                        kind: if as_text { Kind::Text } else { Kind::Ruby },
                        target: PropertyTarget::Argument(ArgumentSlot::Positional(index)),
                        value,
                        as_text,
                    });
                }
                // Every option the helper takes is listed, set or not: its
                // own, then the HTML attributes of the tag it makes, which
                // it takes among them.
                let takes_attributes = catalog::helper_takes_attributes(&call.name);
                let tag = helper_tag(&call, spec.look);
                let mut groups = Vec::new();
                if takes_attributes {
                    groups.push(("Options", IDENTITY));
                }
                groups.push(("Options", catalog::helper_options(&call.name)));
                let own_groups = groups.len();
                if takes_attributes {
                    if !tag.is_empty() {
                        groups.push(("Attributes", catalog::tag_attributes(&tag)));
                    }
                    groups.extend(ATTRIBUTE_GROUPS.iter().copied());
                }
                let option = |key: &str, kind: Kind, group: &'static str| {
                    let (value, as_text) = match call.keyword(key) {
                        Some(argument) => argument_text(&argument.value),
                        None => (String::new(), kind.is_text()),
                    };
                    Property {
                        label: key.to_string().into(),
                        group,
                        kind,
                        target: PropertyTarget::Argument(ArgumentSlot::Keyword(key.to_string())),
                        value,
                        as_text,
                    }
                };
                let listed = |key: &str| {
                    groups
                        .iter()
                        .any(|(_, defs)| defs.iter().any(|def| def.name == key))
                };
                // The options it's given that aren't listed come after its
                // own, and its `data-*` ones after the listed data
                // attributes.
                let (data, others): (Vec<&String>, Vec<&String>) = call
                    .arguments
                    .iter()
                    .filter_map(|argument| argument.key.as_ref())
                    .filter(|key| !listed(key))
                    .partition(|key| takes_attributes && is_data_attribute(key));
                let mut seen = Vec::<&str>::new();
                for (index, (group, defs)) in groups.iter().enumerate() {
                    for def in defs.iter() {
                        if !seen.contains(&def.name) {
                            seen.push(def.name);
                            properties.push(option(def.name, def.kind, group));
                        }
                    }
                    if index + 1 == own_groups {
                        for key in &others {
                            properties.push(option(key, Kind::Ruby, "Options"));
                        }
                    }
                }
                for key in &data {
                    properties.push(option(key, Kind::Ruby, DATA_GROUP));
                }
                return Description {
                    title: match &call.receiver {
                        Some(receiver) => format!("{receiver}.{}", call.name),
                        None => call.name.clone(),
                    },
                    subtitle: "Rails helper",
                    properties,
                };
            }
            let (title, subtitle) = match &node.kind {
                NodeKind::Output(_) => ("<%= %>", "Ruby output"),
                NodeKind::Code(_) => ("<% %>", "Ruby code"),
                NodeKind::Block { .. } => ("Block", "Ruby block"),
                _ => ("Clause", "Clause of a Ruby block"),
            };
            Description {
                title: title.to_string(),
                subtitle,
                properties: vec![Property {
                    label: "Ruby".into(),
                    group: "Properties",
                    kind: Kind::Ruby,
                    target: PropertyTarget::Ruby,
                    value: ruby.code.clone(),
                    as_text: false,
                }],
            }
        }
    }
}

/// Where a row sits in the inspector's list: how deep it is, and, for a row
/// that opens and closes the rows under it, their key and whether they show.
#[derive(Clone, Copy, Default)]
struct RowNesting {
    depth: usize,
    expander: Option<(&'static str, bool)>,
}

impl RowNesting {
    fn child(depth: usize) -> Self {
        Self {
            depth,
            expander: None,
        }
    }
}

/// A row of the inspector's list.
enum InspectorRow {
    /// The property at an index of the inspector's properties.
    Property(usize, RowNesting),
    /// A row that opens and closes the rows under it.
    Compound {
        key: &'static str,
        label: &'static str,
        summary: String,
        open: bool,
        depth: usize,
    },
    /// The row that adds a data attribute of any name.
    DataAddition,
}

/// Whether `property` is the element's `style`, which opens to its CSS.
fn is_style_attribute(property: &Property) -> bool {
    matches!(
        &property.target,
        PropertyTarget::Attribute(name) | PropertyTarget::Argument(ArgumentSlot::Keyword(name))
            if name == "style"
    )
}

/// The inspector of the node starting at `node_start`.
struct Inspector {
    node_start: usize,
    title: String,
    subtitle: &'static str,
    properties: Vec<Property>,
    /// The other elements selected, which a property set is written to as
    /// well. Only the properties they all have are listed.
    others: Vec<usize>,
    /// The properties the elements selected don't all set alike, listed
    /// with no value.
    mixed: Vec<PropertyTarget>,
}

impl Inspector {
    fn property(&self, target: &PropertyTarget) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| &property.target == target)
    }
}

/// Whether `property` is among the ones the inspector's filter finds.
fn matches_filter(property: &Property, filter: &str) -> bool {
    let filter = filter.trim();
    filter.is_empty()
        || property
            .label
            .to_lowercase()
            .contains(&filter.to_lowercase())
}

/// Moves `offset` past `applied`, edits made one after the other, each as
/// its range and the length of what replaced it.
fn shift(offset: usize, applied: &[(Range<usize>, usize)]) -> usize {
    applied.iter().fold(offset, |offset, (range, new_length)| {
        if range.end <= offset {
            offset - range.len() + new_length
        } else {
            offset
        }
    })
}

pub(crate) struct ErbDesigner {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    palette_scroll: ScrollHandle,
    canvas_scroll: ScrollHandle,
    inspector_scroll: ScrollHandle,
    search: Entity<InputField>,
    /// The view's nodes, or why Herb can't read it.
    document: Result<Vec<Node>, String>,
    /// The selected node, by where it starts.
    selected: Option<usize>,
    /// The other nodes selected with Shift- or Cmd-click, by where they
    /// start.
    also_selected: Vec<usize>,
    /// The value being dragged on a number property's name, and the undo
    /// step its changes go in.
    scrub: Option<Scrub>,
    drop_target: Option<DropTarget>,
    /// The drop target the drag move being handled has found so far: every
    /// node under the pointer hears the move, the outermost first.
    drop_candidate: Option<DropTarget>,
    /// The innermost node under the pointer, by where it starts.
    hovered: Option<usize>,
    inspector: Option<Inspector>,
    /// The one field the inspector edits a value in, shown in the row being
    /// typed in.
    property_editor: Entity<InputField>,
    /// What the property being typed in completes with.
    property_suggestions: Rc<RefCell<PropertySuggestions>>,
    /// The row being typed in.
    editing: Option<PropertyTarget>,
    property_filter: Entity<InputField>,
    /// The name and value fields of the Data group's last row, which adds
    /// a `data-*` attribute.
    data_name: Entity<InputField>,
    data_value: Entity<InputField>,
    /// The inspector's groups the user opened or closed, which stay so as
    /// what's set in them changes. The others open by themselves when
    /// something in them is set.
    group_choices: HashMap<&'static str, bool>,
    /// The palette's sections the user opened; they start collapsed.
    opened_sections: HashSet<Section>,
    palette_width: Pixels,
    inspector_width: Pixels,
    /// The Structure view's height when its line with the Object Inspector
    /// was dragged; until then it takes a share of the panel.
    structure_height: Option<Pixels>,
    /// The width of the inspector's names column.
    label_width: Pixels,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    /// Closes the popup last opened from one of the designer's buttons, if
    /// it's still open, and says whether it was.
    open_popup: Option<Box<dyn Fn(&mut App) -> bool>>,
    /// The stylesheets of the page the view is drawn on, and the layout's
    /// elements around it.
    page_styles: css::PageStyles,
    /// Counts the changes of the view and of its page's stylesheets, which
    /// its styles are computed again for.
    document_version: usize,
    styles_version: usize,
    page: Option<ComputedPage>,
    /// The size of the canvas, as it was last laid out, which the page is
    /// as wide as.
    canvas_size: Rc<Cell<gpui::Size<Pixels>>>,
    /// The width the page is laid out at, as a device shows it, or none to
    /// fit it to the canvas.
    device_width: Option<u32>,
    /// The fonts installed, which a `font-family` takes the first of.
    font_names: HashSet<String>,
    /// Whether the remote stylesheets read from their copies have been
    /// fetched again.
    refreshed_remote: bool,
    /// Whether the page is drawn as for a user who prefers dark colors.
    dark_page: bool,
    palette_open: bool,
    inspector_open: bool,
    structure_scroll: ScrollHandle,
    /// The nodes of the Structure panel whose nodes are hidden, by where
    /// they start.
    collapsed: HashSet<usize>,
    /// The pieces of views the user added to the palette.
    custom_items: Vec<PaletteItem>,
    /// Whether the layout's elements around the view are drawn, dimmed.
    show_layout: bool,
    /// Whether the hovered and the selected element show their margin and
    /// padding.
    show_box_model: bool,
    /// Whether elements the page wouldn't show, or shows with no size, are
    /// drawn so they can be found and selected.
    show_hidden: bool,
    /// Whether the layout's nodes are being drawn rather than the view's.
    drawing_layout: Cell<bool>,
    /// What the app has that the inspector's lists offer: models, partials,
    /// Stimulus controllers.
    facts: project_facts::ProjectFacts,
    /// The route helpers `config/routes.rb` defines, as `customers_path`.
    routes: Vec<String>,
    /// The properties of the node just added that its code fills in with
    /// placeholders, which Tab goes through.
    placeholders: Vec<PropertyTarget>,
    _stylesheets_task: Task<()>,
    _refresh_task: Task<()>,
    _custom_items_task: Task<()>,
    _facts_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ErbDesigner {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer_subscription = cx.subscribe_in(
            &buffer,
            window,
            |this, _, event: &BufferEvent, window, cx| match event {
                BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(window, cx),
                BufferEvent::Saved => {
                    // The view's own `<style>` elements are read from disk.
                    this.load_page_styles(window, cx);
                    cx.emit(ItemEvent::UpdateTab);
                }
                BufferEvent::DirtyChanged | BufferEvent::FileHandleChanged => {
                    cx.emit(ItemEvent::UpdateTab);
                }
                _ => {}
            },
        );
        let search = cx.new(|cx| {
            InputField::new(window, cx, "Search components…")
                .start_icon(IconName::MagnifyingGlass)
                .compact()
        });
        let focus_handle = cx.focus_handle();
        let project_subscription = cx.subscribe_in(
            &project,
            window,
            |this, _, event: &project::Event, window, cx| {
                if let project::Event::WorktreeUpdatedEntries(_, changes) = event {
                    let changed = |matches: &dyn Fn(&str) -> bool| {
                        changes
                            .iter()
                            .any(|(path, _, _)| matches(path.as_unix_str()))
                    };
                    if changed(&|path| {
                        path.ends_with(".css") || path.contains("app/views/layouts/")
                    }) {
                        this.load_page_styles(window, cx);
                    }
                    if changed(&|path| {
                        path.ends_with("db/schema.rb")
                            || path.ends_with("config/routes.rb")
                            || path.contains("app/models/")
                            || path.contains("app/javascript/controllers/")
                            || (path.contains("app/views/") && path.contains("/_"))
                    }) {
                        this.load_facts(window, cx);
                    }
                    if changed(&|path| path.ends_with(APP_PALETTE_FILE)) {
                        this.load_custom_items(window, cx);
                    }
                }
            },
        );
        let property_editor = cx.new(|cx| InputField::new(window, cx, ""));
        let property_suggestions = Rc::new(RefCell::new(PropertySuggestions::default()));
        let code_editor = property_editor
            .read(cx)
            .editor()
            .as_any()
            .downcast_ref::<Entity<Editor>>()
            .cloned();
        if let Some(editor) = code_editor {
            editor.update(cx, |editor, _| {
                editor.set_completion_provider(Some(Rc::new(PropertyCompletions(
                    property_suggestions.clone(),
                ))));
            });
        }
        let property_filter = cx.new(|cx| {
            InputField::new(window, cx, "Filter properties…")
                .start_icon(IconName::MagnifyingGlass)
                .compact()
        });
        let data_name = cx.new(|cx| InputField::new(window, cx, "data-…"));
        let data_value = cx.new(|cx| InputField::new(window, cx, "value"));
        // A value is written when its field is left, unless it was left for
        // itself, as when another row is clicked and it moves there.
        let blur_subscription = {
            let this = cx.weak_entity();
            let editor = property_editor.read(cx).editor().clone();
            editor.clone().subscribe(
                Box::new(move |event, window, cx| {
                    if event == ErasedEditorEvent::Blurred
                        && !editor.focus_handle(cx).contains_focused(window, cx)
                    {
                        this.update(cx, |this, cx| {
                            this.commit_editing(window, cx);
                            this.editing = None;
                            cx.notify();
                        })
                        .log_err();
                    }
                }),
                window,
                cx,
            )
        };
        let mut subscriptions = vec![buffer_subscription, project_subscription, blur_subscription];
        subscriptions.extend(redraw_on_edit([&search, &property_filter], window, cx));
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle,
            palette_scroll: ScrollHandle::new(),
            canvas_scroll: ScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            search,
            document: Ok(Vec::new()),
            selected: None,
            also_selected: Vec::new(),
            scrub: None,
            drop_target: None,
            drop_candidate: None,
            hovered: None,
            inspector: None,
            property_editor,
            property_suggestions,
            editing: None,
            property_filter,
            data_name,
            data_value,
            group_choices: HashMap::default(),
            opened_sections: HashSet::default(),
            palette_width: PALETTE_WIDTH,
            inspector_width: INSPECTOR_WIDTH,
            structure_height: None,
            label_width: LABEL_WIDTH,
            context_menu: None,
            open_popup: None,
            page_styles: css::PageStyles::default(),
            document_version: 0,
            styles_version: 0,
            page: None,
            canvas_size: Rc::new(Cell::new(gpui::size(px(800.), px(600.)))),
            device_width: None,
            font_names: HashSet::new(),
            refreshed_remote: false,
            dark_page: false,
            palette_open: true,
            inspector_open: true,
            structure_scroll: ScrollHandle::new(),
            collapsed: HashSet::default(),
            custom_items: Vec::new(),
            show_layout: true,
            show_box_model: true,
            show_hidden: true,
            drawing_layout: Cell::new(false),
            facts: project_facts::ProjectFacts::default(),
            routes: Vec::new(),
            placeholders: Vec::new(),
            _stylesheets_task: Task::ready(()),
            _refresh_task: Task::ready(()),
            _custom_items_task: Task::ready(()),
            _facts_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.reparse(window, cx);
        this.load_page_styles(window, cx);
        this.load_custom_items(window, cx);
        this.load_facts(window, cx);
        this
    }

    /// Reads what the inspector's lists offer from the app: its models and
    /// their columns, partials, Stimulus controllers and routes.
    fn load_facts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.app_root(cx) else {
            return;
        };
        let facts = project_facts::ProjectFacts::load_root(root.clone(), cx);
        let fs = self.project.read(cx).fs().clone();
        self._facts_task = cx.spawn_in(window, async move |this, cx| {
            let facts = facts.await;
            let routes = fs
                .load(&root.join("config/routes.rb"))
                .await
                .map(|source| choices::route_helpers(&source))
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.facts = facts;
                this.routes = routes;
                cx.notify();
            })
            .log_err();
        });
    }

    fn load_page_styles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .buffer
            .read(cx)
            .file()
            .and_then(|file| file.as_local())
            .map(|file| file.abs_path(cx))
        else {
            return;
        };
        let styles = css::load_page_styles(path, cx);
        self._stylesheets_task = cx.spawn_in(window, async move |this, cx| {
            let styles = styles.await;
            this.update_in(cx, |this, window, cx| {
                let cached = styles.cached_remote.clone();
                this.page_styles = styles;
                this.styles_version += 1;
                cx.notify();
                if !this.refreshed_remote && !cached.is_empty() {
                    this.refreshed_remote = true;
                    this.refresh_remote_stylesheets(cached, window, cx);
                }
            })
            .log_err();
        });
    }

    /// Fetches the remote stylesheets read from their copies again, as they
    /// may have changed since, and draws the page with them if they did.
    fn refresh_remote_stylesheets(
        &mut self,
        urls: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let refresh = css::refresh_remote_stylesheets(urls, cx);
        self._refresh_task = cx.spawn_in(window, async move |this, cx| {
            if refresh.await {
                this.update_in(cx, |this, window, cx| this.load_page_styles(window, cx))
                    .log_err();
            }
        });
    }

    /// Computes the styles of the view's elements again, when the view, its
    /// stylesheets, the canvas's size or its light or dark switch changed.
    fn update_page(&mut self, window: &Window) {
        let size = self.canvas_size.get();
        let dark = self.dark_page;
        let key = PageKey {
            document: self.document_version,
            styles: self.styles_version,
            width: f32::from(size.width).round(),
            height: f32::from(size.height).round(),
            dark,
        };
        if self.page.as_ref().is_some_and(|page| page.key == key) {
            return;
        }
        if self.font_names.is_empty() {
            self.font_names = window.text_system().all_font_names().into_iter().collect();
        }
        let mut tree = css::ElementTree::default();
        let mut ancestors = Vec::new();
        let mut elements = HashMap::default();
        let mut layout_elements = HashMap::default();
        if self.page_styles.layout.is_empty() {
            let mut parent = None;
            for ancestor in &self.page_styles.ancestors {
                let index = tree.add(parent, &ancestor.tag, ancestor.attributes.clone());
                ancestors.push(index);
                parent = Some(index);
            }
            add_page_elements(&mut tree, &mut elements, self.nodes(), parent);
        } else {
            // The layout's elements beside the view are matched too, so
            // selectors such as `body > header + main` see them.
            add_layout_elements(
                &mut tree,
                &mut layout_elements,
                &mut elements,
                &mut ancestors,
                &mut Vec::new(),
                &self.page_styles.layout,
                self.nodes(),
            );
        }
        let environment = css::Environment {
            viewport_width: key.width,
            viewport_height: key.height,
            dark,
        };
        let styles = self.page_styles.compute(&tree, &environment);
        let mut root = css::ComputedStyle::initial();
        root.display = css::Display::Block;
        root.color = css::system_color("canvastext", dark);
        root.dark = dark;
        self.page = Some(ComputedPage {
            key,
            styles,
            elements,
            layout_elements,
            ancestors,
            root,
        });
    }

    /// The computed style of the element `node` puts on the page: a node of
    /// the layout while it's being drawn, and of the view otherwise.
    fn element_style(&self, node: &Node) -> Option<&css::ComputedStyle> {
        let page = self.page.as_ref()?;
        let elements = if self.drawing_layout.get() {
            &page.layout_elements
        } else {
            &page.elements
        };
        page.styles.computed.get(*elements.get(&node.range.start)?)
    }

    /// What the author stylesheets give `node`.
    fn applied_styles(&self, node: &Node) -> Vec<css::Applied> {
        let Some(page) = &self.page else {
            return Vec::new();
        };
        page.elements
            .get(&node.range.start)
            .and_then(|index| page.styles.applied.get(*index))
            .map(|applied| applied.iter().map(css::Applied::from).collect())
            .unwrap_or_default()
    }

    /// The font a `font-family` list draws with: its first installed family,
    /// with the generic ones as the browser takes them.
    fn font_family(&self, families: &[String], cx: &App) -> SharedString {
        let installed = |name: &str| self.font_names.contains(name);
        let system = || -> SharedString {
            if cfg!(target_os = "macos") {
                ".SystemUIFont".into()
            } else {
                theme::theme_settings(cx).ui_font(cx).family.clone()
            }
        };
        for family in families {
            match family.to_ascii_lowercase().as_str() {
                "system-ui" | "-apple-system" | "blinkmacsystemfont" | "ui-sans-serif" => {
                    return system();
                }
                "sans-serif" => {
                    return if installed("Helvetica") {
                        "Helvetica".into()
                    } else {
                        system()
                    };
                }
                "serif" | "ui-serif" => {
                    return ["Times New Roman", "Times"]
                        .into_iter()
                        .find(|name| installed(name))
                        .map_or_else(system, SharedString::from);
                }
                "monospace" | "ui-monospace" => {
                    return theme::theme_settings(cx).buffer_font(cx).family.clone();
                }
                _ if installed(family) => return family.clone().into(),
                _ => {}
            }
        }
        ["Times New Roman", "Times"]
            .into_iter()
            .find(|name| installed(name))
            .map_or_else(system, SharedString::from)
    }

    /// Adds `class` to the selected node's classes, or takes it out.
    fn toggle_selected_class(&mut self, class: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_editing(window, cx);
        let Some(property) = self.inspector.as_ref().and_then(|inspector| {
            inspector
                .properties
                .iter()
                .find(|property| is_class_field(property))
                .cloned()
        }) else {
            return;
        };
        let classes = toggle_class(&property.value, class);
        self.write_property(&property, &classes, window, cx);
    }

    fn nodes(&self) -> &[Node] {
        self.document.as_deref().unwrap_or_default()
    }

    fn selected_node(&self) -> Option<&Node> {
        node_at(self.nodes(), self.selected?)
    }

    fn view_path(&self, cx: &App) -> Option<String> {
        let file = self.buffer.read(cx).file()?;
        Some(file.path().as_unix_str().to_string())
    }

    fn reparse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.document = parse_view(&self.buffer.read(cx).text());
        self.document_version += 1;
        if self.selected_node().is_none() {
            self.selected = None;
        }
        let selected = self.selected;
        let nodes = self.document.as_deref().unwrap_or_default();
        self.also_selected.retain(|start| {
            selected.is_some() && Some(*start) != selected && node_at(nodes, *start).is_some()
        });
        self.sync_inspector(window, cx);
        cx.notify();
    }

    /// The nodes selected, the one the inspector shows first.
    fn selection(&self) -> Vec<usize> {
        self.selected
            .into_iter()
            .chain(self.also_selected.iter().copied())
            .collect()
    }

    fn is_selected(&self, start: usize) -> bool {
        self.selected == Some(start) || self.also_selected.contains(&start)
    }

    /// Adds the node at `start` to the selection, or takes it out when it's
    /// in it, as a Shift- or Cmd-click does.
    fn toggle_selected(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let applied = self.commit_inspector(window, cx);
        let start = shift(start, &applied);
        for other in &mut self.also_selected {
            *other = shift(*other, &applied);
        }
        self.selected = self.selected.map(|selected| shift(selected, &applied));
        if self.selected == Some(start) {
            self.selected = (!self.also_selected.is_empty()).then(|| self.also_selected.remove(0));
        } else if let Some(position) = self.also_selected.iter().position(|other| *other == start) {
            self.also_selected.remove(position);
        } else if self.selected.is_none() {
            self.selected = Some(start);
        } else {
            self.also_selected.push(start);
        }
        self.placeholders.clear();
        self.sync_inspector(window, cx);
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        if let Err(error) = &self.document {
            let line = error_line(error)?;
            return Some(Point::new(line.saturating_sub(1), 0));
        }
        let start = self.selected_node()?.range.start;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(start.min(snapshot.len())))
    }

    fn select(&mut self, start: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != start || !self.also_selected.is_empty() {
            self.placeholders.clear();
            let applied = self.commit_inspector(window, cx);
            self.also_selected.clear();
            self.selected = start.map(|start| shift(start, &applied));
            self.sync_inspector(window, cx);
        }
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_inspector(window, cx);
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    /// The folder of the app the view is in, the one above its `app/views`.
    fn app_root(&self, cx: &App) -> Option<PathBuf> {
        let view_abs_path = self
            .buffer
            .read(cx)
            .file()
            .and_then(|file| file.as_local())
            .map(|file| file.abs_path(cx))?;
        let view_abs_path = view_abs_path.to_string_lossy().to_string();
        let index = view_abs_path.find("/app/views/")?;
        Some(PathBuf::from(view_abs_path.get(..index)?))
    }

    /// Opens what the selected node stands for, as a RAD tool opens a
    /// button's handler: the controller action a control sends the browser
    /// to, or the route of a link whose controller isn't found, the partial
    /// a `render` shows; anything else opens its own code.
    fn open_on_double_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_controller_action(window, cx) {
            return;
        }
        let Some(node) = self.selected_node() else {
            return;
        };
        let view_path = self.view_path(cx);
        if let Some(call) = node.helper()
            && let Some(partial) = view_path
                .as_deref()
                .and_then(|view_path| smart_tags::partial_path(&call, view_path))
        {
            self.open_partial(&partial, window, cx);
            return;
        }
        if let Some(route) = link_route(node) {
            self.open_route(route, window, cx);
            return;
        }
        self.show_in_code(window, cx);
    }

    /// Opens the controller action the selected control goes to, writing an
    /// empty one when the controller lacks it, or the route of a link when
    /// the app has no such controller. Returns whether the control goes to
    /// one.
    fn open_controller_action(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(view_path) = self.view_path(cx) else {
            return false;
        };
        let Some(start) = self.selected else {
            return false;
        };
        let Some(target) =
            controller_action::controller_action(&ancestry(self.nodes(), start), &view_path)
        else {
            return false;
        };
        let Some(app_root) = self.app_root(cx) else {
            return false;
        };
        let route = self.selected_node().and_then(link_route);
        self.commit_inspector(window, cx);
        let fs = self.project.read(cx).fs().clone();
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut found = None;
            for controller in &target.controllers {
                let path = app_root
                    .join("app/controllers")
                    .join(format!("{controller}_controller.rb"));
                if fs.is_file(&path).await {
                    found = Some(path);
                    break;
                }
            }
            if found.is_none()
                && let Some(route) = route
            {
                this.update_in(cx, |this, window, cx| this.open_route(route, window, cx))?;
                return anyhow::Ok(());
            }
            let Some(controller_path) = found else {
                let name = target
                    .controllers
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.show_error(
                        format!(
                            "The app has no {}Controller in app/controllers.",
                            camelize(name)
                        ),
                        cx,
                    )
                })?;
                return anyhow::Ok(());
            };
            let item = workspace
                .update_in(cx, |workspace, window, cx| {
                    workspace.open_abs_path(
                        controller_path,
                        OpenOptions {
                            focus: Some(true),
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                })?
                .await?;
            let Some(editor) = item.downcast::<Editor>() else {
                return anyhow::Ok(());
            };
            editor.update_in(cx, |editor, window, cx| {
                let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
                    return;
                };
                let source = buffer.read(cx).text();
                let cursor = match controller_action::action_location(&source, &target.actions) {
                    Some(ActionLocation::Defined(point)) => point,
                    Some(ActionLocation::Missing { at, text, cursor }) => {
                        buffer.update(cx, |buffer, cx| buffer.edit([(at..at, text)], None, cx));
                        cursor
                    }
                    None => return,
                };
                editor.change_selections(
                    SelectionEffects::scroll(Autoscroll::center()),
                    window,
                    cx,
                    |selections| selections.select_ranges([cursor..cursor]),
                );
            })?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
        true
    }

    /// Whether something is being typed in one of the designer's fields.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        [
            &self.search,
            &self.property_editor,
            &self.property_filter,
            &self.data_name,
            &self.data_value,
        ]
        .into_iter()
        .any(|input| input.focus_handle(cx).contains_focused(window, cx))
    }

    // Changing the view

    /// Makes `edit`, selects the node it says, and reads the view again.
    fn apply_view_edit(&mut self, edit: ViewEdit, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer
            .update(cx, |buffer, cx| buffer.edit(edit.edits, None, cx));
        self.selected = edit.select;
        self.also_selected.clear();
        self.reparse(window, cx);
        window.focus(&self.focus_handle, cx);
    }

    /// Makes one edit for a property and reads the view again.
    fn apply_property_edit(
        &mut self,
        (range, new_text): (Range<usize>, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Range<usize>, usize) {
        let new_length = new_text.len();
        self.buffer.update(cx, |buffer, cx| {
            buffer.edit([(range.clone(), new_text)], None, cx)
        });
        self.reparse(window, cx);
        (range, new_length)
    }

    /// Where a component added without a place goes: in the body of a
    /// layout, and at the end of other views.
    fn default_target(&self) -> Option<DropTarget> {
        fn find_body(nodes: &[Node]) -> Option<&Node> {
            nodes.iter().find_map(|node| {
                if node.tag().as_deref() == Some("body") {
                    Some(node)
                } else {
                    find_body(&node.children)
                }
            })
        }
        find_body(self.nodes()).map(|body| DropTarget {
            node: body.range.start,
            placement: Placement::Inside,
        })
    }

    /// Where a double-clicked component goes: in the selected node when it
    /// holds others, and after it otherwise.
    fn selection_target(&self) -> Option<DropTarget> {
        let node = self.selected_node()?;
        Some(DropTarget {
            node: node.range.start,
            placement: if holds_components(node) {
                Placement::Inside
            } else {
                Placement::After
            },
        })
    }

    /// What a component's code depends on when it's put at `target`, or
    /// where a component added without a place goes.
    fn insert_context_at(&self, target: Option<DropTarget>, cx: &App) -> InsertContext {
        let view_path = self.view_path(cx);
        let target = target.or_else(|| self.default_target());
        let mut ancestors = target
            .map(|target| ancestry(self.nodes(), target.node))
            .unwrap_or_default();
        if target.is_some_and(|target| target.placement != Placement::Inside) {
            ancestors.pop();
        }
        insert_context(&ancestors, view_path.as_deref())
    }

    fn insert_component(
        &mut self,
        index: usize,
        target: Option<DropTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(component) = COMPONENTS.get(index) else {
            return;
        };
        if let Err(error) = &self.document {
            self.show_error(self.unreadable_message(error), cx);
            return;
        }
        let applied = self.commit_inspector(window, cx);
        let target = target
            .map(|target| DropTarget {
                node: shift(target.node, &applied),
                ..target
            })
            .or_else(|| self.default_target());
        let version = self.document_version;
        self.insert_snippet(target, component.snippet, window, cx);
        if self.document_version != version {
            self.start_placeholders(window, cx);
        }
    }

    /// Opens the first of the values the component just added was written
    /// with, which Tab goes on to the next of, as a code snippet's
    /// placeholders: the text of a link, then its path.
    fn start_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholders = self
            .inspector
            .as_ref()
            .map(|inspector| {
                inspector
                    .properties
                    .iter()
                    .filter(|property| is_placeholder(property))
                    .map(|property| (property.group, property.target.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // A row is typed in where it shows, so a closed group opens.
        for (group, _) in &placeholders {
            self.group_choices.insert(group, true);
        }
        self.placeholders = placeholders.into_iter().map(|(_, target)| target).collect();
        if let Some(first) = self.placeholders.first().cloned() {
            self.inspector_open = true;
            self.start_editing(first, window, cx);
        }
    }

    /// Writes the placeholder being typed in and opens the next one, or the
    /// one before when not `forward`; past the last, goes back to the canvas.
    fn next_placeholder(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let position = self.editing.as_ref().and_then(|editing| {
            self.placeholders
                .iter()
                .position(|target| target == editing)
        });
        let Some(position) = position.filter(|_| self.editor_focused(window, cx)) else {
            cx.propagate();
            return;
        };
        self.commit_editing(window, cx);
        let next = if forward {
            position.checked_add(1)
        } else {
            position.checked_sub(1)
        };
        match next.and_then(|index| self.placeholders.get(index)).cloned() {
            Some(target) => self.start_editing(target, window, cx),
            None if forward => {
                self.placeholders.clear();
                self.stop_editing(window, cx);
                cx.notify();
            }
            None => {}
        }
    }

    /// Puts the code `snippet` writes for where it goes at `target`, or where
    /// a component added without a place goes.
    fn insert_snippet(
        &mut self,
        target: Option<DropTarget>,
        snippet: impl FnOnce(&InsertContext) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let view_path = self.view_path(cx);
        let edit = match target {
            Some(target) => {
                let mut ancestors = ancestry(nodes, target.node);
                let Some(node) = ancestors.last().copied() else {
                    return;
                };
                if target.placement != Placement::Inside {
                    ancestors.pop();
                }
                let context = insert_context(&ancestors, view_path.as_deref());
                insert(&text, Some(node), target.placement, &snippet(&context))
            }
            None => {
                let context = insert_context(&[], view_path.as_deref());
                insert(&text, None, Placement::Inside, &snippet(&context))
            }
        };
        if let Some(edit) = edit {
            self.apply_view_edit(edit, window, cx);
        }
    }

    fn move_node_to(
        &mut self,
        start: usize,
        target: Option<DropTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let applied = self.commit_inspector(window, cx);
        let start = shift(start, &applied);
        let target = target
            .map(|target| DropTarget {
                node: shift(target.node, &applied),
                ..target
            })
            .or_else(|| self.default_target());
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let Some(node) = node_at(nodes, start) else {
            return;
        };
        let target_node = target.and_then(|target| node_at(nodes, target.node));
        let placement = target.map_or(Placement::Inside, |target| target.placement);
        if let Some(edit) = move_node(&text, node, target_node, placement) {
            self.apply_view_edit(edit, window, cx);
        }
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let applied = self.commit_inspector(window, cx);
        let Some(start) = self.selected.map(|start| shift(start, &applied)) else {
            return;
        };
        if !self.also_selected.is_empty() {
            let text = self.buffer.read(cx).text();
            let nodes = self.selected_standalone_nodes();
            // Removed at once, the ranges are where they were read. The
            // first node's parent starts before every removal inside it.
            let first_parent = nodes.first().and_then(|first| {
                let ancestors = ancestry(self.nodes(), first.range.start);
                ancestors
                    .len()
                    .checked_sub(2)
                    .and_then(|index| ancestors.get(index))
                    .map(|parent| parent.range.start)
            });
            let edits = nodes
                .iter()
                .map(|node| (removal_range(&text, node), String::new()))
                .collect::<Vec<_>>();
            self.apply_view_edit(
                ViewEdit {
                    edits,
                    select: first_parent,
                },
                window,
                cx,
            );
            return;
        }
        let text = self.buffer.read(cx).text();
        let ancestors = ancestry(self.nodes(), start);
        let Some(node) = ancestors.last().copied() else {
            return;
        };
        if !node.stands_alone() {
            self.show_error(
                "A clause such as else goes with its block. Switch to Code to take it out.",
                cx,
            );
            return;
        }
        let mut edit = delete(&text, node);
        // The node's parent starts before it, so the deletion doesn't move it.
        edit.select = ancestors
            .len()
            .checked_sub(2)
            .and_then(|index| ancestors.get(index))
            .map(|parent| parent.range.start);
        self.apply_view_edit(edit, window, cx);
    }

    fn add_new_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let applied = self.commit_inspector(window, cx);
        let Some(start) = self.selected.map(|start| shift(start, &applied)) else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let Some((target, placement, snippet)) = node_at(nodes, start).and_then(new_item) else {
            return;
        };
        let Some(target) = node_at(nodes, target) else {
            return;
        };
        if let Some(edit) = insert(&text, Some(target), placement, &snippet) {
            self.apply_view_edit(edit, window, cx);
        }
    }

    /// Swaps the selected node with the one listed before it, or after it
    /// when `down`.
    fn move_selected(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let applied = self.commit_inspector(window, cx);
        let Some(start) = self.selected.map(|start| shift(start, &applied)) else {
            return;
        };
        let Some(target) = self.move_target(start, down) else {
            return;
        };
        self.move_node_to(start, Some(target), window, cx);
    }

    /// Where Move Up, or Move Down when `down`, puts the node at `start`:
    /// past its neighbor, when both stand on their own.
    fn move_target(&self, start: usize, down: bool) -> Option<DropTarget> {
        let nodes = self.nodes();
        node_at(nodes, start).filter(|node| node.stands_alone())?;
        let (previous, next) = neighbors(nodes, start);
        let (neighbor, placement) = if down {
            (next?, Placement::After)
        } else {
            (previous?, Placement::Before)
        };
        neighbor.stands_alone().then(|| DropTarget {
            node: neighbor.range.start,
            placement,
        })
    }

    fn duplicate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let applied = self.commit_inspector(window, cx);
        let Some(start) = self.selected.map(|start| shift(start, &applied)) else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let Some(node) = node_at(self.nodes(), start).filter(|node| node.stands_alone()) else {
            return;
        };
        if let Some(edit) = duplicate(&text, node) {
            self.apply_view_edit(edit, window, cx);
        }
    }

    fn select_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.selected else {
            cx.propagate();
            return;
        };
        let ancestors = ancestry(self.nodes(), start);
        let parent = ancestors
            .len()
            .checked_sub(2)
            .and_then(|index| ancestors.get(index))
            .map(|parent| parent.range.start);
        self.select(parent, window, cx);
    }

    /// The nodes the Structure view lists, in its order, skipping what's in
    /// a closed node.
    fn listed_nodes(&self) -> Vec<usize> {
        fn walk(nodes: &[Node], collapsed: &HashSet<usize>, listed: &mut Vec<usize>) {
            for node in nodes.iter().filter(|node| node.is_listed()) {
                listed.push(node.range.start);
                if !collapsed.contains(&node.range.start) {
                    walk(&node.children, collapsed, listed);
                }
            }
        }
        let mut listed = Vec::new();
        walk(self.nodes(), &self.collapsed, &mut listed);
        listed
    }

    /// Selects the node listed after the selected one, or before it when
    /// `backward`, and scrolls the Structure view to it.
    fn select_adjacent(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self.listed_nodes();
        let position = self
            .selected
            .and_then(|start| listed.iter().position(|listed| *listed == start));
        let index = match (position, backward) {
            (None, false) => 0,
            (None, true) => listed.len().saturating_sub(1),
            (Some(position), false) => (position + 1).min(listed.len().saturating_sub(1)),
            (Some(position), true) => position.saturating_sub(1),
        };
        let Some(start) = listed.get(index).copied() else {
            return;
        };
        self.select(Some(start), window, cx);
        self.structure_scroll.scroll_to_item(index);
    }

    /// Opens the selected node in the Structure view, or selects its first
    /// child when it's open.
    fn select_first_child(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let start = node.range.start;
        let Some(first) = node
            .children
            .iter()
            .find(|child| child.is_listed())
            .map(|child| child.range.start)
        else {
            return;
        };
        if self.collapsed.remove(&start) {
            cx.notify();
            return;
        }
        self.select(Some(first), window, cx);
        if let Some(index) = self
            .listed_nodes()
            .iter()
            .position(|listed| *listed == first)
        {
            self.structure_scroll.scroll_to_item(index);
        }
    }

    /// Closes the selected node in the Structure view, or selects its parent
    /// when it's closed or has nothing in it.
    fn collapse_or_select_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let start = node.range.start;
        let has_children = node.children.iter().any(|child| child.is_listed());
        if has_children && self.collapsed.insert(start) {
            cx.notify();
            return;
        }
        self.select_parent(window, cx);
        if let Some(index) = self.selected.and_then(|selected| {
            self.listed_nodes()
                .iter()
                .position(|listed| *listed == selected)
        }) {
            self.structure_scroll.scroll_to_item(index);
        }
    }

    /// The selected nodes that can be copied, deleted or moved on their own,
    /// in the view's order, leaving out any inside another one of them.
    fn selected_standalone_nodes(&self) -> Vec<&Node> {
        let nodes = self.nodes();
        let mut selected = self
            .selection()
            .into_iter()
            .filter_map(|start| node_at(nodes, start))
            .filter(|node| node.stands_alone())
            .collect::<Vec<_>>();
        selected.sort_by_key(|node| node.range.start);
        let outermost = selected
            .iter()
            .filter(|node| {
                !selected.iter().any(|other| {
                    other.range != node.range
                        && other.range.start <= node.range.start
                        && node.range.end <= other.range.end
                })
            })
            .copied()
            .collect();
        outermost
    }

    fn copy_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.buffer.read(cx).text();
        let sources = self
            .selected_standalone_nodes()
            .into_iter()
            .map(|node| node_source(&text, node))
            .collect::<Vec<_>>();
        if sources.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(sources.join("\n")));
        true
    }

    fn cut_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_inspector(window, cx);
        if self.copy_selected(cx) {
            self.delete_selected(window, cx);
        }
    }

    /// Puts the code on the clipboard after the selected node, or at the end
    /// of the view when nothing's selected.
    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snippet) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|snippet| !snippet.trim().is_empty())
        else {
            return;
        };
        let applied = self.commit_inspector(window, cx);
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let target = self
            .selected
            .map(|start| shift(start, &applied))
            .and_then(|start| node_at(nodes, start))
            .filter(|node| node.stands_alone());
        let edit = match target {
            Some(target) => insert(&text, Some(target), Placement::After, snippet.trim_end()),
            None => {
                let body = self
                    .default_target()
                    .and_then(|target| node_at(nodes, target.node));
                insert(&text, body, Placement::Inside, snippet.trim_end())
            }
        };
        if let Some(edit) = edit {
            self.apply_view_edit(edit, window, cx);
        }
    }

    fn unreadable_message(&self, error: &str) -> String {
        format!(
            "This view holds markup the visual editor can't show. Switch to Code to change it.\n{error}"
        )
    }

    // Dragging

    fn can_drop(&self, source: DragSource, target: DropTarget) -> bool {
        match source {
            DragSource::Component(_) | DragSource::Custom(_) => true,
            DragSource::Node(start) => node_at(self.nodes(), start).is_some_and(|node| {
                !(node.range.start <= target.node && target.node < node.range.end)
            }),
        }
    }

    /// Starts the search for the node under the pointer, which the nodes
    /// carry on as they hear the move, and settles it after.
    fn start_drag_move(&mut self, cx: &mut Context<Self>) {
        self.drop_candidate = None;
        let designer = cx.weak_entity();
        cx.defer(move |cx| {
            designer
                .update(cx, |this, cx| this.settle_drop_target(cx))
                .log_err();
        });
    }

    /// Settles the drop target once every node under the pointer has heard
    /// the drag move.
    fn settle_drop_target(&mut self, cx: &mut Context<Self>) {
        if self.drop_target != self.drop_candidate {
            self.drop_target = self.drop_candidate;
            cx.notify();
        }
    }

    fn drop_dragged(
        &mut self,
        dragged: &DesignerDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.drop_target.take();
        self.drop_candidate = None;
        // A drag from another designer has its own view's offsets.
        if dragged.designer != cx.entity_id() {
            cx.notify();
            return;
        }
        match dragged.source {
            DragSource::Component(index) => self.insert_component(index, target, window, cx),
            DragSource::Custom(index) => self.insert_custom_item(index, target, window, cx),
            DragSource::Node(start) => self.move_node_to(start, target, window, cx),
        }
        cx.notify();
    }

    // The inspector

    fn sync_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selected_node() else {
            self.inspector = None;
            self.stop_editing(window, cx);
            return;
        };
        let mut description = describe(node);
        add_stimulus_properties(
            &mut description,
            &ancestry(self.nodes(), node.range.start),
            &self.facts,
        );
        let others = self
            .also_selected
            .iter()
            .filter_map(|start| node_at(self.nodes(), *start))
            .collect::<Vec<_>>();
        let mut inspector = Inspector {
            node_start: node.range.start,
            title: description.title,
            subtitle: description.subtitle,
            properties: description.properties,
            others: others.iter().map(|other| other.range.start).collect(),
            mixed: Vec::new(),
        };
        if !others.is_empty() {
            let descriptions = others
                .iter()
                .map(|other| describe(other))
                .collect::<Vec<_>>();
            let property_of = |description: &Description, property: &Property| {
                description
                    .properties
                    .iter()
                    .find(|other| other.target == property.target && other.kind == property.kind)
                    .map(|other| other.value.clone())
            };
            // What's written to several elements at once is an attribute or
            // a style: a helper's arguments differ from one helper to the next.
            inspector.properties.retain(|property| {
                matches!(
                    property.target,
                    PropertyTarget::Attribute(_) | PropertyTarget::Style(_)
                ) && descriptions
                    .iter()
                    .all(|description| property_of(description, property).is_some())
            });
            for property in &mut inspector.properties {
                if descriptions.iter().any(|description| {
                    property_of(description, property).as_ref() != Some(&property.value)
                }) {
                    inspector.mixed.push(property.target.clone());
                    property.value.clear();
                }
            }
            inspector.title = format!("{} Elements", others.len() + 1);
            inspector.subtitle = "The properties they share";
        }
        let same_node = self.inspector.as_ref().is_some_and(|old| {
            old.node_start == inspector.node_start && old.others == inspector.others
        });
        let editing_shown = self
            .editing
            .as_ref()
            .is_some_and(|target| inspector.property(target).is_some());
        self.inspector = Some(inspector);
        if !same_node || !editing_shown {
            self.stop_editing(window, cx);
        }
    }

    /// Closes the row being typed in, without writing it.
    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some()
            && self
                .property_editor
                .focus_handle(cx)
                .contains_focused(window, cx)
        {
            window.focus(&self.focus_handle, cx);
        }
    }

    /// Opens the row of `target` to type its value in.
    fn start_editing(
        &mut self,
        target: PropertyTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.as_ref() == Some(&target) {
            return;
        }
        self.keep_group_open(&target);
        self.commit_editing(window, cx);
        let Some(property) = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(&target))
            .cloned()
        else {
            return;
        };
        let placeholder = if property.as_text { "" } else { "Ruby" };
        let editor = self.property_editor.read(cx).editor().clone();
        editor.set_placeholder_text(placeholder, window, cx);
        let shown = property.value.clone();
        *self.property_suggestions.borrow_mut() = PropertySuggestions {
            values: self.suggestions(&property, cx),
            per_word: is_class_field(&property),
        };
        self.property_editor
            .update(cx, |input, cx| input.set_text(&shown, window, cx));
        self.editing = Some(target);
        window.focus(&self.property_editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// The values the field of `property` completes with: the stylesheets'
    /// classes for a class list, or else what its pickers list.
    fn suggestions(&self, property: &Property, cx: &App) -> Vec<String> {
        let mut values = if is_class_field(property) {
            self.page_styles
                .classes()
                .into_iter()
                .map(|(class, _)| class)
                .collect::<Vec<_>>()
        } else {
            let mut values = self
                .image_choices(property)
                .into_iter()
                .filter_map(|(choice, _, _)| choice_text(&property.target, &choice))
                .chain(
                    self.app_choices(property, cx)
                        .iter()
                        .filter_map(|choice| choice_text(&property.target, choice)),
                )
                .collect::<Vec<_>>();
            values.extend(
                property
                    .kind
                    .choices()
                    .iter()
                    .map(|choice| choice.to_string()),
            );
            values
        };
        let mut seen = HashSet::new();
        values.retain(|value| !value.is_empty() && seen.insert(value.clone()));
        values
    }

    /// Sets the property of `target` to `value` and writes it, as when it's
    /// picked from a list.
    fn set_property(
        &mut self,
        target: &PropertyTarget,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_group_open(target);
        if self.editing.as_ref() == Some(target) {
            self.stop_editing(window, cx);
        } else {
            self.commit_editing(window, cx);
        }
        let Some(property) = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(target))
            .cloned()
        else {
            return;
        };
        if property.value != value {
            self.write_property(&property, value, window, cx);
        }
    }

    /// Opens the selected Ruby tag's code in a dialog, to edit on several
    /// lines.
    fn open_ruby_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_editing(window, cx);
        let Some((title, code)) = self.inspector.as_ref().and_then(|inspector| {
            let property = inspector.property(&PropertyTarget::Ruby)?;
            Some((format!("Edit {}", inspector.title), property.value.clone()))
        }) else {
            return;
        };
        let languages = self.project.read(cx).languages().clone();
        let designer = cx.weak_entity();
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    RubyCodeDialog::new(
                        title,
                        &code,
                        languages,
                        move |code, window, cx| {
                            designer
                                .update(cx, |this, cx| {
                                    this.set_property(&PropertyTarget::Ruby, &code, window, cx);
                                    window.focus(&this.focus_handle, cx);
                                })
                                .log_err();
                        },
                        window,
                        cx,
                    )
                });
            })
            .log_err();
    }

    /// Moves the number being typed in by `steps` steps, as ↑ and ↓ do, and
    /// writes it. Returns whether the row holds a number.
    fn step_editing(&mut self, steps: f64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.editing.clone() else {
            return false;
        };
        let PropertyTarget::Style(name) = &target else {
            return false;
        };
        let typed = self.property_editor.read(cx).text(cx);
        let Some(value) = stepped_value(&name, &typed, steps) else {
            return false;
        };
        self.property_editor
            .update(cx, |input, cx| input.set_text(&value, window, cx));
        self.commit_editing(window, cx);
        true
    }

    /// Starts dragging the number of the property of `target` from `x`.
    fn start_scrub(&mut self, target: PropertyTarget, x: Pixels, cx: &mut Context<Self>) {
        let origin = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(&target))
            .map(|property| property.value.clone())
            .unwrap_or_default();
        self.scrub = Some(Scrub {
            target,
            origin_x: x,
            origin,
        });
        cx.notify();
    }

    /// Sets the number being dragged as the pointer, at `x`, says: a step
    /// for every two pixels.
    fn scrub_to(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Scrub {
            target,
            origin_x,
            origin,
        }) = self.scrub.clone()
        else {
            return;
        };
        let PropertyTarget::Style(name) = &target else {
            return;
        };
        let steps = f64::from(((x - origin_x) / px(2.)).round());
        let Some(value) = stepped_value(&name, &origin, steps) else {
            return;
        };
        let current = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(&target))
            .map(|property| property.value.clone());
        if current.as_deref() != Some(value.as_str()) {
            self.set_property(&target, &value, window, cx);
        }
    }

    /// Writes the row being typed in, and returns the edit made.
    fn commit_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Range<usize>, usize)> {
        self.commit_editing(window, cx)
    }

    /// Writes the row being typed in when its value was changed, and returns
    /// the edits made.
    fn commit_editing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Range<usize>, usize)> {
        let Some(target) = self.editing.clone() else {
            return Vec::new();
        };
        let Some(property) = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(&target))
            .cloned()
        else {
            return Vec::new();
        };
        let typed = self.property_editor.read(cx).text(cx);
        let value = match &property.target {
            PropertyTarget::Style(name) => with_length_units(name, &typed, &property.value),
            _ => typed,
        };
        if value == property.value {
            return Vec::new();
        }
        self.write_property(&property, &value, window, cx)
    }

    /// Makes `value` the value of `property`, of every element selected, and
    /// returns the edits made, one after the other.
    fn write_property(
        &mut self,
        property: &Property,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Range<usize>, usize)> {
        let Some(inspector) = self.inspector.as_ref() else {
            return Vec::new();
        };
        if !inspector.others.is_empty() {
            return self.write_property_to_all(property, value, window, cx);
        }
        let text = self.buffer.read(cx).text();
        let Some(node) = node_at(self.nodes(), inspector.node_start) else {
            return Vec::new();
        };
        if property.target == PropertyTarget::Tag {
            let level = value.trim().to_ascii_lowercase();
            if !HEADINGS.contains(&level.as_str()) {
                self.show_error("A heading's level is one of h1 to h6.", cx);
                if self.editing.as_ref() == Some(&property.target) {
                    self.property_editor
                        .update(cx, |input, cx| input.set_text(&property.value, window, cx));
                }
                return Vec::new();
            }
            if let Some(edit) = rename_element(&text, node, &level) {
                self.apply_view_edit(edit, window, cx);
            }
            return Vec::new();
        }
        let edit = property_edit(&text, node, property, value);
        let Some(edit) = edit else {
            if let PropertyTarget::Argument(ArgumentSlot::Positional(_)) = property.target {
                self.show_error(
                    format!(
                        "{} can't be set before the arguments ahead of it.",
                        property.label
                    ),
                    cx,
                );
            }
            if self.editing.as_ref() == Some(&property.target) {
                self.property_editor
                    .update(cx, |input, cx| input.set_text(&property.value, window, cx));
            }
            return Vec::new();
        };
        vec![self.apply_property_edit(edit, window, cx)]
    }

    /// Writes `value` to `property` of each element selected, as one change
    /// that's undone at once, and keeps them selected.
    fn write_property_to_all(
        &mut self,
        property: &Property,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Range<usize>, usize)> {
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let mut edits = self
            .selection()
            .into_iter()
            .filter_map(|start| node_at(nodes, start))
            .filter_map(|node| property_edit(&text, node, property, value))
            .collect::<Vec<_>>();
        // From the last to the first, each edit's range is still where it was
        // read, and the edits made are listed one after the other as `shift`
        // takes them.
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut applied = Vec::new();
        self.buffer.update(cx, |buffer, cx| {
            buffer.start_transaction();
            let mut earliest = usize::MAX;
            for (range, new_text) in edits {
                if range.end > earliest {
                    continue;
                }
                earliest = range.start;
                applied.push((range.clone(), new_text.len()));
                buffer.edit([(range, new_text)], None, cx);
            }
            buffer.end_transaction(cx);
        });
        self.selected = self.selected.map(|start| shift(start, &applied));
        for start in &mut self.also_selected {
            *start = shift(*start, &applied);
        }
        self.reparse(window, cx);
        applied
    }

    fn editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.editing.is_some()
            && self
                .property_editor
                .focus_handle(cx)
                .contains_focused(window, cx)
    }

    fn data_addition_focused(&self, window: &Window, cx: &App) -> bool {
        self.data_name.focus_handle(cx).contains_focused(window, cx)
            || self
                .data_value
                .focus_handle(cx)
                .contains_focused(window, cx)
    }

    /// Adds the `data-*` attribute typed in the Data group's last row: to an
    /// element as an attribute, and to a helper as an option.
    fn commit_data_addition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inspector) = &self.inspector else {
            return;
        };
        let typed = self.data_name.read(cx).text(cx);
        let Some(name) = data_attribute_name(&typed) else {
            return;
        };
        let value = self.data_value.read(cx).text(cx);
        let text = self.buffer.read(cx).text();
        let Some(node) = node_at(self.nodes(), inspector.node_start) else {
            return;
        };
        let edit = match &node.kind {
            NodeKind::Element { .. } if value.is_empty() => {
                set_flag_attribute(&text, node, &name, true)
            }
            NodeKind::Element { .. } => set_attribute(&text, node, &name, &value),
            _ => node.helper().and_then(|call| {
                let code = if value.is_empty() {
                    "true".to_string()
                } else {
                    argument_code(&value, true)
                };
                set_argument(&call, &ArgumentSlot::Keyword(name), &code)
            }),
        };
        let (name_input, value_input) = (self.data_name.clone(), self.data_value.clone());
        if let Some(edit) = edit {
            self.apply_property_edit(edit, window, cx);
            name_input.update(cx, |input, cx| input.set_text("", window, cx));
            value_input.update(cx, |input, cx| input.set_text("", window, cx));
            window.focus(&name_input.focus_handle(cx), cx);
        }
    }

    fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.property_filter
            .focus_handle(cx)
            .contains_focused(window, cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_focused(window, cx) {
            self.commit_editing(window, cx);
            self.stop_editing(window, cx);
        } else if self.data_addition_focused(window, cx) {
            self.commit_data_addition(window, cx);
        } else if self.filter_focused(window, cx) {
            // Enter in the filter opens the first property it finds.
            let filter = self.property_filter.read(cx).text(cx);
            let first = self.inspector.as_ref().and_then(|inspector| {
                inspector
                    .properties
                    .iter()
                    .find(|property| matches_filter(property, &filter))
                    .map(|property| property.target.clone())
            });
            if let Some(target) = first {
                self.start_editing(target, window, cx);
            }
        } else if self.selected.is_some() {
            self.show_in_code(window, cx);
        }
    }

    /// Escape: puts back what a field held, or clears the search, and goes
    /// back to the canvas.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_focused(window, cx) {
            self.stop_editing(window, cx);
        } else if self.data_addition_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        } else if self.filter_focused(window, cx) {
            self.property_filter
                .update(cx, |filter, cx| filter.set_text("", window, cx));
            window.focus(&self.focus_handle, cx);
        } else if self.search.focus_handle(cx).contains_focused(window, cx) {
            self.search
                .update(cx, |search, cx| search.set_text("", window, cx));
            window.focus(&self.focus_handle, cx);
        } else {
            cx.propagate();
        }
        cx.notify();
    }

    fn deploy_context_menu(
        &mut self,
        start: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(start), window, cx);
        let stands_alone = self.selected_node().is_some_and(Node::stands_alone);
        let focus_handle = self.focus_handle.clone();
        let designer = cx.weak_entity();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Show in Code", ShowElementInCode.boxed_clone())
                .action("Select Parent", SelectParent.boxed_clone())
                .when(stands_alone, |menu| {
                    menu.separator()
                        .action("Duplicate", DuplicateElement.boxed_clone())
                        .action("Delete", DeleteElement.boxed_clone())
                        .separator()
                        .entry("Add to Palette…", None, move |window, cx| {
                            designer
                                .update(cx, |this, cx| this.add_selected_to_palette(window, cx))
                                .log_err();
                        })
                })
        });
        self.show_menu(menu, position, window, cx);
    }

    fn deploy_custom_item_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.custom_items.get(index) else {
            return;
        };
        // Moving goes past the components of other palettes and categories,
        // which the palette doesn't list beside it.
        let neighbor = |step: isize| {
            let mut position = index as isize + step;
            while let Some(other) = usize::try_from(position)
                .ok()
                .and_then(|position| self.custom_items.get(position))
            {
                if other.scope == item.scope && other.category == item.category {
                    return Some(position as usize);
                }
                position += step;
            }
            None
        };
        let (previous, next) = (neighbor(-1), neighbor(1));
        let other_scope = match item.scope {
            PaletteScope::App => (PaletteScope::User, "Move to All Apps' Palette"),
            PaletteScope::User => (PaletteScope::App, "Move to This App's Palette"),
        };
        let designer = cx.weak_entity();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            let update = {
                let designer = designer.clone();
                move |change: fn(&mut Vec<PaletteItem>, usize),
                      window: &mut Window,
                      cx: &mut App| {
                    designer
                        .update(cx, |this, cx| {
                            let mut items = this.custom_items.clone();
                            if index < items.len() {
                                change(&mut items, index);
                                this.save_custom_items(items, window, cx);
                            }
                        })
                        .log_err();
                }
            };
            let swap = {
                let designer = designer.clone();
                move |other: usize, window: &mut Window, cx: &mut App| {
                    designer
                        .update(cx, |this, cx| {
                            let mut items = this.custom_items.clone();
                            if index < items.len() && other < items.len() {
                                items.swap(index, other);
                                this.save_custom_items(items, window, cx);
                            }
                        })
                        .log_err();
                }
            };
            let (target_scope, move_label) = other_scope;
            menu.entry("Edit…", None, {
                let designer = designer.clone();
                move |window, cx| {
                    designer
                        .update(cx, |this, cx| this.edit_custom_item(index, window, cx))
                        .log_err();
                }
            })
            .entry("Duplicate", None, {
                let update = update.clone();
                move |window, cx| {
                    update(
                        |items, index| {
                            if let Some(item) = items.get(index).cloned() {
                                let name = unique_name(&item.name, items);
                                items.insert(index + 1, PaletteItem { name, ..item });
                            }
                        },
                        window,
                        cx,
                    )
                }
            })
            .separator()
            .when_some(previous, |menu, previous| {
                let swap = swap.clone();
                menu.entry("Move Up", None, move |window, cx| {
                    swap(previous, window, cx)
                })
            })
            .when_some(next, |menu, next| {
                let swap = swap.clone();
                menu.entry("Move Down", None, move |window, cx| swap(next, window, cx))
            })
            .entry(move_label, None, {
                let designer = designer.clone();
                move |window, cx| {
                    designer
                        .update(cx, |this, cx| {
                            let mut items = this.custom_items.clone();
                            let Some(item) = items.get(index).cloned() else {
                                return;
                            };
                            items.remove(index);
                            let others = items
                                .iter()
                                .filter(|other| other.scope == target_scope)
                                .cloned()
                                .collect::<Vec<_>>();
                            items.push(PaletteItem {
                                name: unique_name(&item.name, &others),
                                scope: target_scope,
                                ..item
                            });
                            this.save_custom_items(items, window, cx);
                        })
                        .log_err();
                }
            })
            .separator()
            .entry("Remove from Palette", None, move |window, cx| {
                update(
                    |items, index| {
                        items.remove(index);
                    },
                    window,
                    cx,
                )
            })
        });
        self.show_menu(menu, position, window, cx);
    }

    /// The file the components of the palette `scope` are kept in: this
    /// app's, in the app so they're the project's, or every app's.
    fn palette_path(&self, scope: PaletteScope, cx: &App) -> Option<PathBuf> {
        match scope {
            PaletteScope::App => Some(self.app_root(cx)?.join(APP_PALETTE_FILE)),
            PaletteScope::User => Some(user_palette_path()),
        }
    }

    fn load_custom_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = [PaletteScope::App, PaletteScope::User]
            .into_iter()
            .filter_map(|scope| Some((scope, self.palette_path(scope, cx)?)))
            .collect::<Vec<_>>();
        let fs = self.project.read(cx).fs().clone();
        self._custom_items_task = cx.spawn_in(window, async move |this, cx| {
            let mut items = Vec::new();
            for (scope, path) in paths {
                // A file is only there once a component has been added to it.
                if let Ok(text) = fs.load(&path).await {
                    items.extend(parse_palette_items(&text, scope));
                }
            }
            this.update(cx, |this, cx| {
                this.custom_items = items;
                cx.notify();
            })
            .log_err();
        });
    }

    /// Keeps `items` as the palette's components, writing the file of each
    /// palette whose components changed.
    fn save_custom_items(
        &mut self,
        items: Vec<PaletteItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of_scope = |items: &[PaletteItem], scope: PaletteScope| {
            items
                .iter()
                .filter(|item| item.scope == scope)
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut writes = Vec::new();
        for scope in [PaletteScope::App, PaletteScope::User] {
            if of_scope(&items, scope) == of_scope(&self.custom_items, scope) {
                continue;
            }
            let Some(path) = self.palette_path(scope, cx) else {
                self.show_error(
                    "This app's palette is kept in the app, and this view isn't in one.",
                    cx,
                );
                return;
            };
            writes.push((path, write_palette_items(&items, scope)));
        }
        self.custom_items = items;
        cx.notify();
        let fs = self.project.read(cx).fs().clone();
        cx.spawn_in(window, async move |this, cx| {
            for (path, text) in writes {
                let saved = async {
                    if let Some(directory) = path.parent() {
                        fs.create_dir(directory).await?;
                    }
                    fs.atomic_write(path.clone(), text).await
                }
                .await;
                if let Err(error) = saved {
                    this.update(cx, |this, cx| {
                        this.show_error(format!("Couldn't save the palette: {error}"), cx)
                    })?;
                }
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    /// The categories a component can go in: the user's, then the palette's
    /// own sections.
    fn palette_categories(&self) -> Vec<String> {
        let mut categories = vec![DEFAULT_CATEGORY.to_string()];
        for item in &self.custom_items {
            if !categories.contains(&item.category) {
                categories.push(item.category.clone());
            }
        }
        for section in Section::ALL {
            let title = section.title().to_string();
            if !categories.contains(&title) {
                categories.push(title);
            }
        }
        categories
    }

    /// Opens the dialog that adds the selected element to the palette.
    fn add_selected_to_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let ancestors = ancestry(self.nodes(), node.range.start);
        let view_path = self.view_path(cx);
        let context = insert_context(
            ancestors.split_last().map_or(&[], |(_, outer)| outer),
            view_path.as_deref(),
        );
        let others = self
            .custom_items
            .iter()
            .filter(|item| item.scope == PaletteScope::App)
            .cloned()
            .collect::<Vec<_>>();
        let item = PaletteItem::new(
            unique_name(&node_label(node), &others),
            node_source(&text, node),
        );
        self.open_palette_item_dialog(item, None, palette_placement(&context), window, cx);
    }

    /// Opens the dialog that adds a component written from scratch.
    fn new_custom_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.insert_context_at(self.selection_target(), cx);
        let others = self
            .custom_items
            .iter()
            .filter(|item| item.scope == PaletteScope::App)
            .cloned()
            .collect::<Vec<_>>();
        let item = PaletteItem::new(unique_name("Component", &others), String::new());
        self.open_palette_item_dialog(item, None, palette_placement(&context), window, cx);
    }

    fn edit_custom_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.custom_items.get(index).cloned() else {
            return;
        };
        let context = self.insert_context_at(self.selection_target(), cx);
        self.open_palette_item_dialog(item, Some(index), palette_placement(&context), window, cx);
    }

    /// Opens the dialog of `item`, which replaces the component at `editing`
    /// when saved, or is added to the palette.
    fn open_palette_item_dialog(
        &mut self,
        item: PaletteItem,
        editing: Option<usize>,
        placement: palette_item_dialog::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_editing(window, cx);
        let others = self
            .custom_items
            .iter()
            .enumerate()
            .filter(|(index, _)| Some(*index) != editing)
            .map(|(_, item)| item.clone())
            .collect::<Vec<_>>();
        let categories = self.palette_categories();
        let language = self.buffer.read(cx).language().cloned();
        let designer = cx.weak_entity();
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    PaletteItemDialog::new(
                        item,
                        editing.is_some(),
                        placement,
                        categories,
                        &others,
                        language,
                        move |item, window, cx| {
                            designer
                                .update(cx, |this, cx| {
                                    let mut items = this.custom_items.clone();
                                    match editing.and_then(|index| items.get_mut(index)) {
                                        Some(edited) => *edited = item,
                                        None => items.push(item),
                                    }
                                    this.palette_open = true;
                                    this.save_custom_items(items, window, cx);
                                    window.focus(&this.focus_handle, cx);
                                })
                                .log_err();
                        },
                        window,
                        cx,
                    )
                });
            })
            .log_err();
    }

    fn insert_custom_item(
        &mut self,
        index: usize,
        target: Option<DropTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.custom_items.get(index).cloned() else {
            return;
        };
        if let Err(error) = &self.document {
            self.show_error(self.unreadable_message(error), cx);
            return;
        }
        let applied = self.commit_inspector(window, cx);
        let target = target
            .map(|target| DropTarget {
                node: shift(target.node, &applied),
                ..target
            })
            .or_else(|| self.default_target());
        self.insert_snippet(
            target,
            move |context| palette_item_dialog::expand(&item.code, &palette_placement(context)),
            window,
            cx,
        );
    }

    /// Opens the smart tag of the node at `start`, once the columns of its
    /// form's model and its partial are read.
    fn deploy_smart_tag(
        &mut self,
        start: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(start), window, cx);
        let Some(node) = self.selected_node() else {
            return;
        };
        let start = node.range.start;
        let view_path = self.view_path(cx);
        let reads = smart_tag_reads(&ancestry(self.nodes(), start), view_path.as_deref());
        let app_root = self.app_root(cx);
        let fs = self.project.read(cx).fs().clone();
        let version = self.document_version;
        cx.spawn_in(window, async move |this, cx| {
            let mut facts = SmartTagFacts::default();
            if let Some(app_root) = &app_root {
                facts.rails_major_version =
                    project_facts::read_rails_major_version(&fs, app_root).await;
                if let Some(class) = &reads.model {
                    facts.columns = project_facts::model_columns(&fs, app_root, class).await;
                }
                if let Some(partial) = &reads.partial {
                    let path = partial_file(app_root, partial);
                    facts.partial_source = fs.load(&path).await.ok();
                    facts.partial_exists = facts.partial_source.is_some();
                }
                if let Some(controller) = &reads.controller {
                    facts.controller_source = fs.load(&app_root.join(controller)).await.ok();
                }
                if reads.stimulus_controllers {
                    facts.stimulus_controllers =
                        stimulus_controllers(&fs, &app_root.join("app/javascript/controllers"))
                            .await;
                }
                if reads.images {
                    facts.images = images(&fs, &app_root.join("app/assets/images")).await;
                }
            }
            this.update_in(cx, |this, window, cx| {
                if this.document_version == version {
                    this.show_smart_tag(start, position, &facts, window, cx);
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn show_smart_tag(
        &mut self,
        start: usize,
        position: gpui::Point<Pixels>,
        facts: &SmartTagFacts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.buffer.read(cx).text();
        let view_path = self.view_path(cx);
        let tag = smart_tag(&text, self.nodes(), start, view_path.as_deref(), facts);
        let version = self.document_version;
        let designer = cx.entity().downgrade();
        let focus_handle = self.focus_handle.clone();
        let entry = move |designer: &WeakEntity<Self>, task: SmartTask| {
            let designer = designer.clone();
            move |window: &mut Window, cx: &mut App| {
                designer
                    .update(cx, |this, cx| {
                        this.run_smart_task(task.clone(), version, window, cx)
                    })
                    .log_err();
            }
        };
        let menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            menu = menu.context(focus_handle);
            if tag.entries.is_empty() {
                return menu.label("Nothing to do here");
            }
            for smart_entry in tag.entries {
                match smart_entry {
                    SmartEntry::Task(label, task) => {
                        menu = menu.entry(label, None, entry(&designer, task));
                    }
                    SmartEntry::Submenu(label, items) => {
                        let designer = designer.clone();
                        menu = menu.submenu(label, move |mut menu, _, _| {
                            for (label, task) in &items {
                                menu =
                                    menu.entry(label.clone(), None, entry(&designer, task.clone()));
                            }
                            menu
                        });
                    }
                }
            }
            menu
        });
        self.show_menu(menu, position, window, cx);
    }

    fn run_smart_task(
        &mut self,
        task: SmartTask,
        version: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_version != version {
            return;
        }
        match task {
            SmartTask::GoToAction => {
                self.open_controller_action(window, cx);
            }
            SmartTask::OpenPartial(partial) => self.open_partial(&partial, window, cx),
            SmartTask::Edit(edit) => self.apply_view_edit(edit, window, cx),
            SmartTask::ExtractPartial(start) => self.extract_to_partial(start, window, cx),
            SmartTask::MoveTextToLocale(start) => self.move_text_to_locale(start, window, cx),
            SmartTask::PermitFields {
                controller,
                model,
                fields,
            } => {
                let Some(app_root) = self.app_root(cx) else {
                    return;
                };
                self.open_app_file(
                    app_root.join(controller),
                    move |source| {
                        let (range, new_text) = smart_tags::permit_edit(source, &model, &fields)?;
                        let cursor = range.start + new_text.len();
                        Some((Some((range, new_text)), cursor))
                    },
                    window,
                    cx,
                )
                .detach_and_log_err(cx);
            }
            SmartTask::GoToRoute(name) => self.open_route(name, window, cx),
            SmartTask::AddValidation { model, attribute } => {
                self.add_validation(&model, attribute, window, cx)
            }
        }
    }

    /// Opens `config/routes.rb` where it defines the route named `name`.
    fn open_route(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app_root) = self.app_root(cx) else {
            return;
        };
        self.open_app_file(
            app_root.join("config/routes.rb"),
            move |source| Some((None, smart_tags::route_offset(source, &name)?)),
            window,
            cx,
        )
        .detach_and_log_err(cx);
    }

    /// Opens the app's file at `path`, makes the edit `change` gives for its
    /// text, and puts the cursor where it says, in the text after the edit.
    /// Resolves to the file's editor.
    fn open_app_file(
        &mut self,
        path: PathBuf,
        change: impl FnOnce(&str) -> Option<(Option<(Range<usize>, String)>, usize)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<Option<Entity<Editor>>>> {
        let workspace = self.workspace.clone();
        let fs = self.project.read(cx).fs().clone();
        cx.spawn_in(window, async move |this, cx| {
            if !fs.is_file(&path).await {
                let name = path.to_string_lossy().to_string();
                this.update(cx, |this, cx| {
                    this.show_error(format!("{name} doesn't exist."), cx)
                })?;
                return Ok(None);
            }
            let item = workspace
                .update_in(cx, |workspace, window, cx| {
                    workspace.open_abs_path(
                        path,
                        OpenOptions {
                            focus: Some(true),
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                })?
                .await?;
            let Some(editor) = item.downcast::<Editor>() else {
                return Ok(None);
            };
            editor.update_in(cx, |editor, window, cx| {
                let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
                    return;
                };
                let source = buffer.read(cx).text();
                let Some((edit, cursor)) = change(&source) else {
                    return;
                };
                if let Some((range, new_text)) = edit {
                    buffer.update(cx, |buffer, cx| buffer.edit([(range, new_text)], None, cx));
                }
                let cursor = buffer.read(cx).offset_to_point(cursor);
                editor.change_selections(
                    SelectionEffects::scroll(Autoscroll::center()),
                    window,
                    cx,
                    |selections| selections.select_ranges([cursor..cursor]),
                );
            })?;
            Ok(Some(editor))
        })
    }

    /// Opens the model `model` and the dialog for a validation of
    /// `attribute` in it.
    fn add_validation(
        &mut self,
        model: &str,
        attribute: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(app_root) = self.app_root(cx) else {
            return;
        };
        let opened = self.open_app_file(
            app_root.join(smart_tags::model_file(model)),
            |_| Some((None, 0)),
            window,
            cx,
        );
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Some(editor) = opened.await? else {
                return anyhow::Ok(());
            };
            workspace.update_in(cx, |workspace, window, cx| {
                ValidationDialog::toggle_for_attribute(
                    editor.downgrade(),
                    &attribute,
                    workspace,
                    window,
                    cx,
                )
            })?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    /// Moves the node at `start` into a new partial in the view's folder,
    /// named after it, and renders the partial in its place.
    fn extract_to_partial(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view_path), Some(app_root)) = (self.view_path(cx), self.app_root(cx)) else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let nodes = self.nodes();
        let Some(node) = node_at(nodes, start) else {
            return;
        };
        let base = smart_tags::partial_name_for(node);
        let Some((content, _)) = smart_tags::extract_partial(&text, nodes, start, &base) else {
            return;
        };
        let fs = self.project.read(cx).fs().clone();
        let version = self.document_version;
        cx.spawn_in(window, async move |this, cx| {
            let mut number = 1;
            let (name, path) = loop {
                let name = if number == 1 {
                    base.clone()
                } else {
                    format!("{base}_{number}")
                };
                let Some(partial) = smart_tags::partial_in_view_folder(&view_path, &name) else {
                    return anyhow::Ok(());
                };
                let path = partial_file(&app_root, &partial);
                if !fs.is_file(&path).await {
                    break (name, path);
                }
                number += 1;
            };
            if let Some(folder) = path.parent() {
                fs.create_dir(folder).await?;
            }
            fs.atomic_write(path, content).await?;
            this.update_in(cx, |this, window, cx| {
                if this.document_version != version {
                    return;
                }
                let text = this.buffer.read(cx).text();
                if let Some((_, edit)) =
                    smart_tags::extract_partial(&text, this.nodes(), start, &name)
                {
                    this.apply_view_edit(edit, window, cx);
                }
            })?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    /// Moves the text of the node at `start` into `config/locales/en.yml`,
    /// under the view's scope, and translates it in its place.
    fn move_text_to_locale(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view_path), Some(app_root)) = (self.view_path(cx), self.app_root(cx)) else {
            return;
        };
        let Some(scope) = smart_tags::locale_scope(&view_path) else {
            return;
        };
        let Some((_, value)) = node_at(self.nodes(), start).and_then(smart_tags::locale_text)
        else {
            return;
        };
        let path = app_root.join("config/locales/en.yml");
        let fs = self.project.read(cx).fs().clone();
        let version = self.document_version;
        cx.spawn_in(window, async move |this, cx| {
            let source = fs.load(&path).await.unwrap_or_default();
            let base = smart_tags::locale_key(&value);
            let mut number = 1;
            let key = loop {
                let key = if number == 1 {
                    base.clone()
                } else {
                    format!("{base}_{number}")
                };
                match locale_editor::translation(&source, "en", &format!("{scope}.{key}")) {
                    Some(existing) if existing != value => number += 1,
                    _ => break key,
                }
            };
            let updated = match locale_editor::with_translation(
                &source,
                "en",
                &format!("{scope}.{key}"),
                &value,
            ) {
                Ok(updated) => updated,
                Err(error) => {
                    this.update(cx, |this, cx| this.show_error(error, cx))?;
                    return anyhow::Ok(());
                }
            };
            if let Some(folder) = path.parent() {
                fs.create_dir(folder).await?;
            }
            fs.atomic_write(path, updated).await?;
            this.update_in(cx, |this, window, cx| {
                if this.document_version != version {
                    return;
                }
                let Some((range, _)) =
                    node_at(this.nodes(), start).and_then(smart_tags::locale_text)
                else {
                    return;
                };
                this.apply_view_edit(
                    ViewEdit {
                        edits: vec![(range, format!("<%= t(\".{key}\") %>"))],
                        select: Some(start),
                    },
                    window,
                    cx,
                );
            })?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    /// Opens the partial at `partial` under `app/views`, writing an empty one
    /// when it's missing.
    fn open_partial(&mut self, partial: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app_root) = self.app_root(cx) else {
            return;
        };
        let path = partial_file(&app_root, partial);
        let fs = self.project.read(cx).fs().clone();
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |_, cx| {
            if !fs.is_file(&path).await {
                if let Some(folder) = path.parent() {
                    fs.create_dir(folder).await?;
                }
                fs.create_file(&path, Default::default()).await?;
            }
            workspace
                .update_in(cx, |workspace, window, cx| {
                    workspace.open_abs_path(
                        path,
                        OpenOptions {
                            focus: Some(true),
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                })?
                .await?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    fn show_menu(
        &mut self,
        menu: Entity<ContextMenu>,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&menu.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                if this
                    .context_menu
                    .as_ref()
                    .is_some_and(|(menu, _, _)| menu.focus_handle(cx).contains_focused(window, cx))
                {
                    window.focus(&this.focus_handle, cx);
                }
                this.context_menu = None;
                cx.notify();
            });
        self.context_menu = Some((menu, position, subscription));
        cx.notify();
    }

    /// Closes the designer's open menus and pickers, saying whether any was
    /// open.
    fn dismiss_popups(&mut self, cx: &mut Context<Self>) -> bool {
        let mut dismissed = false;
        if let Some((menu, _, _)) = &self.context_menu {
            menu.update(cx, |_, cx| cx.emit(DismissEvent));
            dismissed = true;
        }
        if let Some(dismiss) = self.open_popup.take() {
            dismissed |= dismiss(cx);
        }
        dismissed
    }

    // Rendering: the palette

    /// The palette's row of the component the user added at `index`, whose
    /// code is shown filled in for `context`.
    fn custom_item_row(
        &self,
        index: usize,
        item: &PaletteItem,
        context: &InsertContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let label = SharedString::from(item.name.clone());
        let code = palette_item_dialog::expand(&item.code, &palette_placement(context));
        let palette = match item.scope {
            PaletteScope::App => "this app's palette",
            PaletteScope::User => "every app's palette",
        };
        let mut description = String::new();
        if !item.description.is_empty() {
            description.push_str(&item.description);
            description.push_str("\n\n");
        }
        description.push_str(&format!(
            "From {palette}. Drag onto the view or into code, or double-click to add after the selection. Right-click to edit or remove it."
        ));
        h_flex()
            .id(("erb-custom-component", index))
            .w_full()
            .gap_1p5()
            .px_1()
            .py_0p5()
            .rounded_sm()
            .cursor_grab()
            .hover(|style| style.bg(colors.ghost_element_hover))
            .child(
                Icon::new(palette_icon(&item.icon))
                    .size(IconSize::Small)
                    .color(Color::Accent),
            )
            .child(
                Label::new(label.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx)
                    .truncate(),
            )
            .tooltip(code_tooltip(description, Some(code.clone())))
            .on_drag(
                DraggedText {
                    text: code.into(),
                    source: cx.entity_id(),
                    item: COMPONENTS.len() + index,
                },
                move |_, _, _, cx| {
                    cx.new(|_| DragPreview {
                        label: label.clone(),
                    })
                },
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    let target = this.selection_target();
                    this.insert_custom_item(index, target, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.deploy_custom_item_menu(index, event.position, window, cx);
                }),
            )
            .into_any_element()
    }

    /// The palette's items, under the headings of their sections.
    fn render_palette(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors().clone();
        let query = self.search.read(cx).text(cx).trim().to_lowercase();
        let designer = cx.entity_id();
        let context = self.insert_context_at(self.selection_target(), cx);
        let in_form = InsertContext {
            form: Some("form".to_string()),
            ..context.clone()
        };
        // What's dropped in the code editor can't know the form it goes in.
        let code_context = InsertContext {
            form: None,
            ..context.clone()
        };
        let mut items = Vec::new();
        let custom_items = self
            .custom_items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                query.is_empty()
                    || item.name.to_lowercase().contains(&query)
                    || item.description.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        // The user's own categories come first; a component put in one of
        // the palette's sections is listed there.
        let mut categories = Vec::<&str>::new();
        for (_, item) in &custom_items {
            let in_section = Section::ALL
                .iter()
                .any(|section| section.title() == item.category);
            if !in_section && !categories.contains(&item.category.as_str()) {
                categories.push(&item.category);
            }
        }
        for category in categories {
            let in_category = custom_items
                .iter()
                .filter(|(_, item)| item.category == category)
                .collect::<Vec<_>>();
            items.push(
                h_flex()
                    .w_full()
                    .gap_1()
                    .pt_2()
                    .pb_0p5()
                    .child(
                        Label::new(category.to_string())
                            .size(LabelSize::Small)
                            .weight(FontWeight::SEMIBOLD)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1())
                    .child(
                        Label::new(in_category.len().to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .into_any_element(),
            );
            for (index, item) in in_category {
                items.push(self.custom_item_row(*index, item, &code_context, cx));
            }
        }
        for section in Section::ALL {
            let components = COMPONENTS
                .iter()
                .enumerate()
                .filter(|(_, component)| {
                    component.section == section
                        && (query.is_empty() || component.name.contains(query.as_str()))
                })
                .collect::<Vec<_>>();
            let section_custom_items = custom_items
                .iter()
                .filter(|(_, item)| item.category == section.title())
                .collect::<Vec<_>>();
            if components.is_empty() && section_custom_items.is_empty() {
                continue;
            }
            // A search shows what it finds whatever was collapsed.
            let open = !query.is_empty() || self.opened_sections.contains(&section);
            items.push(
                h_flex()
                    .id(SharedString::from(format!(
                        "erb-palette-section-{}",
                        section.title()
                    )))
                    .w_full()
                    .gap_1()
                    .pt_2()
                    .pb_0p5()
                    .cursor_pointer()
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(
                        Label::new(section.title())
                            .size(LabelSize::Small)
                            .weight(FontWeight::SEMIBOLD)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1())
                    .child(
                        Label::new((components.len() + section_custom_items.len()).to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .when(query.is_empty(), |header| {
                        header.on_click(cx.listener(move |this, _, _, cx| {
                            if !this.opened_sections.remove(&section) {
                                this.opened_sections.insert(section);
                            }
                            cx.notify();
                        }))
                    })
                    .into_any_element(),
            );
            if !open {
                continue;
            }
            for (index, item) in section_custom_items {
                items.push(self.custom_item_row(*index, item, &code_context, cx));
            }
            for (index, component) in components {
                let label = SharedString::from(component.name);
                let code = (component.snippet)(&context);
                // A field outside a form is written as its `_tag` helper,
                // which doesn't fill in from a record.
                let outside_form = context.form.is_none() && (component.snippet)(&in_form) != code;
                let description = if outside_form {
                    "Not in a form: adds the field's _tag helper. Select something in a form_with to add the form builder's field."
                } else {
                    "Drag onto the view, or double-click to add after the selection."
                };
                let preview = Some(code);
                items.push(
                    h_flex()
                        .id(("erb-component", index))
                        .w_full()
                        .gap_1p5()
                        .px_1()
                        .py_0p5()
                        .rounded_sm()
                        .cursor_grab()
                        .hover(|style| style.bg(colors.ghost_element_hover))
                        .when(outside_form, |item| item.opacity(0.5))
                        .child(
                            Icon::new(component.icon)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            Label::new(label.clone())
                                .size(LabelSize::Small)
                                .buffer_font(cx),
                        )
                        .tooltip(code_tooltip(description, preview))
                        .on_drag(
                            DraggedText {
                                text: (component.snippet)(&code_context).into(),
                                source: designer,
                                item: index,
                            },
                            move |_, _, _, cx| {
                                cx.new(|_| DragPreview {
                                    label: label.clone(),
                                })
                            },
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                let target = this.selection_target();
                                this.insert_component(index, target, window, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
        }
        if items.is_empty() {
            items.push(
                div()
                    .pt_2()
                    .child(
                        Label::new("No components match the search.")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element(),
            );
        }
        items
    }

    /// The palette, on the right as Delphi's Tool Palette is.
    fn render_palette_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        v_flex()
            .relative()
            .flex_none()
            .w(self.palette_width)
            .h_full()
            .min_h_0()
            .child(self.resize_handle(SidePanel::Palette, cx))
            .border_l_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .pr_1()
                    .child(panel_title("Palette"))
                    .child(
                        IconButton::new("erb-new-palette-component", IconName::Plus)
                            .icon_size(IconSize::XSmall)
                            .tooltip(Tooltip::text("New Palette Component…"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.new_custom_item(window, cx)),
                            ),
                    ),
            )
            .child(div().flex_none().px_1p5().pb_1().child(self.search.clone()))
            .child(scrolling_list(
                "erb-palette",
                &self.palette_scroll,
                self.render_palette(cx),
                window,
                cx,
            ))
            .into_any_element()
    }

    /// The Structure view above the Object Inspector, on the left as in
    /// Delphi.
    fn render_left_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        v_flex()
            .relative()
            .flex_none()
            .w(self.inspector_width)
            .h_full()
            .min_h_0()
            .child(self.resize_handle(SidePanel::Inspector, cx))
            .border_r_1()
            .border_color(colors.border_variant)
            // The panel takes the drag of its line, so the drag's position
            // comes with the panel's bounds.
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<DraggedStructureEdge>, _, cx| {
                    let tallest =
                        (event.bounds.size.height - MIN_STRUCTURE_HEIGHT).max(MIN_STRUCTURE_HEIGHT);
                    this.structure_height = Some(
                        (event.event.position.y - event.bounds.top())
                            .clamp(MIN_STRUCTURE_HEIGHT, tallest),
                    );
                    cx.notify();
                },
            ))
            .child(
                v_flex()
                    .relative()
                    .flex_none()
                    .map(|structure| match self.structure_height {
                        Some(height) => structure.h(height),
                        None => structure.h(relative(0.35)),
                    })
                    .min_h_0()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(
                        h_flex()
                            .flex_none()
                            .justify_between()
                            .pr_1()
                            .child(panel_title("Structure"))
                            .child(self.render_structure_tools(cx)),
                    )
                    .child(scrolling_list(
                        "erb-structure",
                        &self.structure_scroll,
                        self.render_structure(cx),
                        window,
                        cx,
                    ))
                    .child(
                        // Half of the strip lies over the inspector, so the
                        // line is easy to grab.
                        div()
                            .id("erb-structure-resize")
                            .absolute()
                            .left_0()
                            .w_full()
                            .bottom(-RESIZE_HANDLE_WIDTH / 2.)
                            .h(RESIZE_HANDLE_WIDTH)
                            .cursor_row_resize()
                            .on_drag(DraggedStructureEdge, |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.new(|_| DraggedStructureEdge)
                            })
                            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                                if event.click_count() == 2 {
                                    this.structure_height = None;
                                    cx.notify();
                                }
                            }))
                            .occlude(),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(panel_title("Object Inspector"))
                    .child(self.render_inspector(window, cx)),
            )
            .into_any_element()
    }

    /// The Structure view's buttons, as Delphi's: add an item to the selected
    /// list, table or select, delete the selected node, and move it past the
    /// node before or after it.
    fn render_structure_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected_node();
        let can_add = selected.and_then(new_item).is_some();
        let can_delete = selected.is_some_and(|node| node.stands_alone());
        let can_move = |down| {
            self.selected
                .is_some_and(|start| self.move_target(start, down).is_some())
        };
        let tool = |id: &'static str,
                    icon: IconName,
                    tooltip: &'static str,
                    enabled: bool,
                    action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            IconButton::new(id, icon)
                .icon_size(IconSize::XSmall)
                .icon_color(Color::Muted)
                .disabled(!enabled)
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    action(this, window, cx);
                }))
        };
        h_flex()
            .gap_0p5()
            .child(tool(
                "erb-structure-add",
                IconName::Plus,
                "Add New Item",
                can_add,
                |this, window, cx| this.add_new_item(window, cx),
            ))
            .child(tool(
                "erb-structure-delete",
                IconName::Trash,
                "Delete Selected",
                can_delete,
                |this, window, cx| this.delete_selected(window, cx),
            ))
            .child(tool(
                "erb-structure-up",
                IconName::ArrowUp,
                "Move Up",
                can_move(false),
                |this, window, cx| this.move_selected(false, window, cx),
            ))
            .child(tool(
                "erb-structure-down",
                IconName::ArrowDown,
                "Move Down",
                can_move(true),
                |this, window, cx| this.move_selected(true, window, cx),
            ))
            .into_any_element()
    }

    /// The view's nodes as a tree, which selects, opens and closes them, and
    /// takes drags to move them, as Delphi's Structure view does.
    fn render_structure(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        self.structure_rows(self.nodes(), 0, &mut rows, cx);
        if rows.is_empty() {
            rows.push(
                Label::new("The view is empty.")
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .into_any_element(),
            );
        }
        rows
    }

    fn structure_rows(
        &self,
        nodes: &[Node],
        depth: usize,
        rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let colors = cx.theme().colors().clone();
        let has_listed_children = |node: &Node| node.children.iter().any(Node::is_listed);
        // Rows with no chevron among their siblings leave out its room, so
        // their icons sit under their parent's; any chevron keeps the room
        // for all, so siblings' icons line up.
        let chevron_room = depth == 0
            || nodes
                .iter()
                .filter(|node| node.is_listed())
                .any(has_listed_children);
        let indent = STRUCTURE_INDENT * depth as f32;
        for node in nodes.iter().filter(|node| node.is_listed()) {
            let start = node.range.start;
            let has_children = has_listed_children(node);
            let open = has_children && !self.collapsed.contains(&start);
            let selected = self.is_selected(start);
            let dragging = cx.has_active_drag();
            let target = self
                .drop_target
                .filter(|target| dragging && target.node == start);
            let accepts_inside = node.inner.is_some();
            let branch = matches!(node.kind, NodeKind::Branch(_));
            let label = SharedString::from(node_label(node));
            let designer = cx.entity_id();
            let chevron = div()
                .id(("erb-structure-toggle", start))
                .flex_none()
                .size(px(12.))
                .when(has_children, |toggle| {
                    toggle
                        .cursor_pointer()
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.collapsed.remove(&start) {
                                this.collapsed.insert(start);
                            }
                            cx.notify();
                        }))
                });
            rows.push(
                h_flex()
                    .id(("erb-structure-row", start))
                    .relative()
                    .flex_none()
                    .w_full()
                    .gap_0p5()
                    .pl(indent)
                    .pr_0p5()
                    .py(px(1.))
                    .rounded_sm()
                    .cursor_pointer()
                    .when(selected, |row| row.bg(colors.ghost_element_selected))
                    .when(!selected, |row| {
                        row.hover(|row| row.bg(colors.ghost_element_hover))
                    })
                    .when(
                        target.is_some_and(|target| target.placement == Placement::Inside),
                        |row| row.bg(colors.drop_target_background),
                    )
                    .when(chevron_room, |row| row.child(chevron))
                    .child(
                        Icon::new(node_icon(node))
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(
                        div().min_w_0().pl_1().child(
                            Label::new(label.clone())
                                .size(LabelSize::XSmall)
                                .buffer_font(cx)
                                .truncate(),
                        ),
                    )
                    .when_some(
                        target.filter(|target| target.placement != Placement::Inside),
                        |row, target| {
                            row.child(
                                div()
                                    .absolute()
                                    .left(indent)
                                    .right_0()
                                    .h(px(2.))
                                    .bg(colors.text_accent)
                                    .when(target.placement == Placement::After, |line| {
                                        line.bottom_0()
                                    })
                                    .when(target.placement == Placement::Before, |line| {
                                        line.top_0()
                                    }),
                            )
                        },
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.hovered = Some(start);
                        } else if this.hovered == Some(start) {
                            this.hovered = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        if adds_to_selection(event, cx) {
                            this.toggle_selected(start, window, cx);
                            return;
                        }
                        this.select(Some(start), window, cx);
                        if event.click_count() >= 2 {
                            this.show_in_code(window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.deploy_context_menu(start, event.position, window, cx);
                        }),
                    )
                    .when(node.stands_alone(), |row| {
                        row.on_drag(
                            DesignerDrag {
                                designer,
                                source: DragSource::Node(start),
                            },
                            move |_, _, _, cx| {
                                cx.new(|_| DragPreview {
                                    label: label.clone(),
                                })
                            },
                        )
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DesignerDrag>, _, cx| {
                            let dragged = event.drag(cx).clone();
                            this.drag_over(dragged, start, accepts_inside, branch, event, cx);
                        },
                    ))
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedText>, _, cx| {
                            let dragged = palette_drag(event.drag(cx));
                            this.drag_over(dragged, start, accepts_inside, branch, event, cx);
                        },
                    ))
                    .on_drop(cx.listener(|this, dragged: &DesignerDrag, window, cx| {
                        this.drop_dragged(dragged, window, cx)
                    }))
                    .on_drop(cx.listener(|this, dragged: &DraggedText, window, cx| {
                        this.drop_dragged(&palette_drag(dragged), window, cx)
                    }))
                    .into_any_element(),
            );
            if open {
                self.structure_rows(&node.children, depth + 1, rows, cx);
            }
        }
    }

    // Rendering: the canvas

    fn render_canvas(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let message = |text: String| {
            div()
                .p_2()
                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                .into_any_element()
        };
        let (content, background) = match &self.document {
            Err(error) => (
                v_flex()
                    .items_start()
                    .child(message(self.unreadable_message(error)))
                    .when_some(error_line(error), |content, line| {
                        content.child(
                            div().px_1().child(
                                Button::new("erb-show-problem", format!("Show Line {line}"))
                                    .label_size(LabelSize::Small)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_in_code(window, cx)
                                    })),
                            ),
                        )
                    })
                    .into_any_element(),
                colors.panel_background,
            ),
            Ok(nodes) if nodes.is_empty() => (
                message("The view is empty. Drag a component from the palette onto it.".into()),
                colors.panel_background,
            ),
            Ok(nodes) => (self.render_page(nodes, cx), self.page_background()),
        };
        let readable = self.document.is_ok();
        let unavailable = self.page_styles.unavailable.first().map(|url| {
            h_flex()
                .flex_none()
                .w_full()
                .px_2()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(colors.border_variant)
                .child(
                    Icon::new(IconName::Warning)
                        .size(IconSize::XSmall)
                        .color(Color::Warning),
                )
                .child(
                    Label::new(format!(
                        "Couldn't fetch {url}, so the page is drawn without it."
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
                )
        });
        let canvas_size = self.canvas_size.clone();
        // The page is as wide as the canvas, which is only known once it's
        // laid out: a new size draws the page again.
        let measure = canvas(
            move |bounds, window, _| {
                if canvas_size.get() != bounds.size {
                    canvas_size.set(bounds.size);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .child(self.render_path_bar(cx))
            .children(unavailable)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        // A device's width may be wider than the canvas, so
                        // the page scrolls sideways; auto margins center it
                        // without cutting off its left side.
                        h_flex()
                            .id("erb-canvas-frame")
                            .size_full()
                            .overflow_x_scroll()
                            .when(self.device_width.is_some(), |frame| {
                                frame.bg(colors.panel_background)
                            })
                            .child(
                                div()
                                    .relative()
                                    .h_full()
                                    .map(|page| match self.device_width {
                                        Some(width) => page
                                            .flex_none()
                                            .w(px(width as f32))
                                            .mx_auto()
                                            .border_x_1()
                                            .border_color(colors.border_variant),
                                        None => page.flex_1().min_w_0(),
                                    })
                                    .child(measure)
                                    .child(
                                        v_flex()
                                            .id("erb-canvas")
                                            .size_full()
                                            .bg(background)
                                            .overflow_y_scroll()
                                            .track_scroll(&self.canvas_scroll)
                                            // Nodes stop the moves over them, so the canvas
                                            // hears only the ones over no node.
                                            .on_mouse_move(cx.listener(
                                                |this, _: &MouseMoveEvent, _, cx| {
                                                    if this.hovered.take().is_some() {
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                                if !hovered && this.hovered.take().is_some() {
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(
                                                |this, _: &ClickEvent, window, cx| {
                                                    window.focus(&this.focus_handle, cx);
                                                    this.select(None, window, cx);
                                                },
                                            ))
                                            .when(readable, |canvas| {
                                                canvas
                                    .on_drop(cx.listener(
                                        |this, dragged: &DesignerDrag, window, cx| {
                                            this.drop_dragged(dragged, window, cx)
                                        },
                                    ))
                                    .on_drop(cx.listener(
                                        |this, dragged: &DraggedText, window, cx| {
                                            this.drop_dragged(&palette_drag(dragged), window, cx)
                                        },
                                    ))
                                            })
                                            .child(content),
                                    ),
                            ),
                    )
                    .vertical_scrollbar_for(&self.canvas_scroll, window, cx),
            )
            .into_any_element()
    }

    fn render_path_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let ancestors = self
            .selected
            .map(|start| ancestry(self.nodes(), start))
            .unwrap_or_default();
        let mut parts = Vec::new();
        let last = ancestors.len().saturating_sub(1);
        for (index, node) in ancestors.iter().enumerate() {
            if index > 0 {
                parts.push(
                    Icon::new(IconName::ChevronRight)
                        .size(IconSize::XSmall)
                        .color(Color::Muted)
                        .into_any_element(),
                );
            }
            let start = node.range.start;
            parts.push(
                Button::new(("erb-path", index), shorten(&node_label(node), 28))
                    .label_size(LabelSize::Small)
                    .start_icon(
                        Icon::new(node_icon(node))
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .color(if index == last {
                        Color::Default
                    } else {
                        Color::Muted
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.select(Some(start), window, cx)
                        }),
                    )
                    .into_any_element(),
            );
        }
        if parts.is_empty() {
            parts.push(
                Label::new("Select an element to see where it is in the view.")
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .into_any_element(),
            );
        }
        let palette_toggle = IconButton::new(
            "erb-toggle-palette",
            if self.palette_open {
                IconName::ThreadsSidebarRightOpen
            } else {
                IconName::ThreadsSidebarRightClosed
            },
        )
        .icon_size(IconSize::Small)
        .toggle_state(self.palette_open)
        .tooltip(Tooltip::text(if self.palette_open {
            "Hide Palette"
        } else {
            "Show Palette"
        }))
        .on_click(cx.listener(|this, _, _, cx| {
            this.palette_open = !this.palette_open;
            cx.notify();
        }));
        let inspector_toggle = IconButton::new(
            "erb-toggle-inspector",
            if self.inspector_open {
                IconName::ThreadsSidebarLeftOpen
            } else {
                IconName::ThreadsSidebarLeftClosed
            },
        )
        .icon_size(IconSize::Small)
        .toggle_state(self.inspector_open)
        .tooltip(Tooltip::text(if self.inspector_open {
            "Hide Structure and Object Inspector"
        } else {
            "Show Structure and Object Inspector"
        }))
        .on_click(cx.listener(|this, _, _, cx| {
            this.inspector_open = !this.inspector_open;
            cx.notify();
        }));
        let dark_switch = Switch::new(
            "erb-dark-page",
            if self.dark_page {
                ToggleState::Selected
            } else {
                ToggleState::Unselected
            },
        )
        .label("Dark")
        .label_size(LabelSize::Small)
        .on_click(cx.listener(|this, state: &ToggleState, _, cx| {
            this.dark_page = *state == ToggleState::Selected;
            cx.notify();
        }));
        h_flex()
            .flex_none()
            .w_full()
            .min_h(px(30.))
            .px_1()
            .gap_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(inspector_toggle)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .overflow_x_hidden()
                    .children(parts),
            )
            .child(self.render_device_menu(cx))
            .child(self.render_visual_aids(cx))
            .child(dark_switch)
            .child(palette_toggle)
            .into_any_element()
    }

    /// The menu of the widths the page is laid out at, Tailwind's
    /// breakpoints, so its `@media` rules apply as they would there.
    fn render_device_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let designer = cx.weak_entity();
        let current = self.device_width;
        let label = DEVICES
            .iter()
            .find(|(_, width)| *width == current)
            .map_or("Fit", |(name, _)| name);
        PopoverMenu::new("erb-device")
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for (name, width) in DEVICES {
                        let designer = designer.clone();
                        let label = match width {
                            Some(width) => format!("{name}  {width} px"),
                            None => format!("{name} to the Canvas"),
                        };
                        menu = menu.toggleable_entry(
                            label,
                            *width == current,
                            IconPosition::Start,
                            None,
                            move |_, cx| {
                                designer
                                    .update(cx, |this, cx| {
                                        this.device_width = *width;
                                        cx.notify();
                                    })
                                    .log_err();
                            },
                        );
                    }
                    menu
                }))
            }))
            .trigger(
                Button::new("erb-device-button", label)
                    .label_size(LabelSize::Small)
                    .end_icon(
                        Icon::new(IconName::ChevronDown)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .tooltip(Tooltip::text("Page Width")),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// The menu of what the canvas draws besides the page, as Visual
    /// Studio's Visual Aids: the layout around the view, margins and
    /// padding, and the elements the page doesn't show.
    fn render_visual_aids(&self, cx: &mut Context<Self>) -> AnyElement {
        let designer = cx.weak_entity();
        PopoverMenu::new("erb-visual-aids")
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let (layout, box_model, hidden) = designer
                    .read_with(cx, |this, _| {
                        (this.show_layout, this.show_box_model, this.show_hidden)
                    })
                    .ok()?;
                let toggle = move |change: fn(&mut ErbDesigner)| {
                    let designer = designer.clone();
                    move |_: &mut Window, cx: &mut App| {
                        designer
                            .update(cx, |this, cx| {
                                change(this);
                                cx.notify();
                            })
                            .log_err();
                    }
                };
                Some(ContextMenu::build(window, cx, move |menu, _, _| {
                    menu.toggleable_entry(
                        "Layout Around the View",
                        layout,
                        IconPosition::Start,
                        None,
                        toggle(|this| this.show_layout = !this.show_layout),
                    )
                    .toggleable_entry(
                        "Margin and Padding",
                        box_model,
                        IconPosition::Start,
                        None,
                        toggle(|this| this.show_box_model = !this.show_box_model),
                    )
                    .toggleable_entry(
                        "Hidden and Empty Elements",
                        hidden,
                        IconPosition::Start,
                        None,
                        toggle(|this| this.show_hidden = !this.show_hidden),
                    )
                }))
            }))
            .trigger_with_tooltip(
                IconButton::new("erb-visual-aids-button", IconName::Eye).icon_size(IconSize::Small),
                Tooltip::text("Visual Aids"),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// What the page's canvas is painted: the root's background, or the
    /// body's when the root has none, or the color scheme's canvas color.
    fn page_background(&self) -> Hsla {
        let Some(page) = &self.page else {
            return gpui::transparent_black();
        };
        page.ancestors
            .iter()
            .take(2)
            .filter_map(|index| page.styles.computed.get(*index))
            .map(|style| style.background_color)
            .find(|color| color.a > 0.)
            .unwrap_or_else(|| css::system_color("canvas", page.key.dark))
            .into()
    }

    /// The view drawn on its page: in the layout's elements around its
    /// `<%= yield %>`, which give it their styles but aren't drawn as nodes.
    fn render_page(&self, nodes: &[Node], cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.page else {
            return div().into_any_element();
        };
        // The layout's own nodes are drawn around the view, dimmed and out
        // of reach, as Web Forms drew a master page around its content.
        if self.show_layout && !page.layout_elements.is_empty() {
            self.drawing_layout.set(true);
            let flow = Flow {
                parent: &page.root,
                width: page.key.width,
            };
            let content = self.render_children(&self.page_styles.layout, flow, cx);
            self.drawing_layout.set(false);
            return div().children(content).into_any_element();
        }
        let ancestors = page
            .ancestors
            .iter()
            .filter_map(|index| page.styles.computed.get(*index))
            .collect::<Vec<_>>();
        let mut widths = Vec::new();
        let mut available = page.key.width;
        for style in &ancestors {
            widths.push(available);
            available = content_width(style, available);
        }
        let flow = Flow {
            parent: ancestors.last().copied().unwrap_or(&page.root),
            width: available,
        };
        let mut content = self.render_children(nodes, flow, cx);
        if ancestors.is_empty() {
            return self
                .styled_box(&page.root, page.key.width, cx)
                .children(content)
                .into_any_element();
        }
        // The canvas is painted the root's background, or the body's when
        // the root has none, which is then not painted again.
        let body_on_canvas = ancestors
            .first()
            .is_some_and(|root| root.background_color.a == 0.);
        for (depth, (style, width)) in ancestors.iter().zip(&widths).enumerate().rev() {
            let mut element = self.styled_box(style, *width, cx);
            if depth == 0 || (depth == 1 && body_on_canvas) {
                element.style().background = None;
            }
            content = vec![element.children(content).into_any_element()];
        }
        div().children(content).into_any_element()
    }

    /// A box drawn as CSS draws an element styled `style`, laid out in a box
    /// `basis` pixels wide: its own box, its content's layout and its text.
    fn styled_box(&self, style: &css::ComputedStyle, basis: f32, cx: &App) -> Div {
        let (frame_x, frame_y) = frame_size(style, basis);
        // GPUI sizes a box by its border box, as `box-sizing: border-box`
        // does.
        let size = |dimension: &css::Dimension, frame: f32| match dimension {
            css::Dimension::Length(length) if !style.border_box => {
                Some(px(length.resolve(basis) + frame).into())
            }
            dimension => dimension_length(dimension, basis),
        };
        let max_size = |length: &Option<css::Length>, frame: f32| -> Option<gpui::Length> {
            let length = length.as_ref()?;
            Some(if style.border_box {
                definite(length, basis).into()
            } else {
                px(length.resolve(basis) + frame).into()
            })
        };
        let mut element = layout_box(style, content_width(style, basis), div());
        let target = element.style();
        target.size.width = size(&style.width, frame_x);
        target.size.height = size(&style.height, frame_y);
        if style.min_width != css::Dimension::Auto {
            target.min_size.width = size(&style.min_width, frame_x);
        }
        if style.min_height != css::Dimension::Auto {
            target.min_size.height = size(&style.min_height, frame_y);
        }
        target.max_size.width = max_size(&style.max_width, frame_x);
        target.max_size.height = max_size(&style.max_height, frame_y);
        target.margin.top = dimension_length(&style.margin.top, basis);
        target.margin.right = dimension_length(&style.margin.right, basis);
        target.margin.bottom = dimension_length(&style.margin.bottom, basis);
        target.margin.left = dimension_length(&style.margin.left, basis);
        target.padding.top = Some(definite(&style.padding.top, basis));
        target.padding.right = Some(definite(&style.padding.right, basis));
        target.padding.bottom = Some(definite(&style.padding.bottom, basis));
        target.padding.left = Some(definite(&style.padding.left, basis));
        let border = &style.border;
        target.border_widths.top = Some(px(border.top.width).into());
        target.border_widths.right = Some(px(border.right.width).into());
        target.border_widths.bottom = Some(px(border.bottom.width).into());
        target.border_widths.left = Some(px(border.left.width).into());
        // GPUI draws every side in one color and style.
        if let Some(side) = [&border.top, &border.right, &border.bottom, &border.left]
            .into_iter()
            .find(|side| side.width > 0.)
        {
            target.border_color = Some(side.color.into());
            if matches!(
                side.style,
                css::BorderStyle::Dashed | css::BorderStyle::Dotted
            ) {
                target.border_style = Some(gpui::BorderStyle::Dashed);
            }
        }
        let radius_basis = match &style.width {
            css::Dimension::Length(width) => width.resolve(basis),
            _ => basis,
        };
        let [top_left, top_right, bottom_right, bottom_left] = &style.radius;
        target.corner_radii.top_left = Some(px(top_left.resolve(radius_basis)).into());
        target.corner_radii.top_right = Some(px(top_right.resolve(radius_basis)).into());
        target.corner_radii.bottom_right = Some(px(bottom_right.resolve(radius_basis)).into());
        target.corner_radii.bottom_left = Some(px(bottom_left.resolve(radius_basis)).into());
        if !style.box_shadow.is_empty() {
            target.box_shadow = Some(
                style
                    .box_shadow
                    .iter()
                    .map(|shadow| gpui::BoxShadow {
                        color: shadow.color.into(),
                        offset: gpui::point(px(shadow.offset_x), px(shadow.offset_y)),
                        blur_radius: px(shadow.blur),
                        spread_radius: px(shadow.spread),
                        inset: shadow.inset,
                    })
                    .collect(),
            );
        }
        let overflow = |overflow: css::Overflow| match overflow {
            css::Overflow::Visible => None,
            css::Overflow::Clip => Some(gpui::Overflow::Clip),
            _ => Some(gpui::Overflow::Hidden),
        };
        target.overflow.x = overflow(style.overflow_x);
        target.overflow.y = overflow(style.overflow_y);
        if matches!(
            style.position,
            css::Position::Absolute | css::Position::Fixed | css::Position::Relative
        ) {
            if style.position != css::Position::Relative {
                target.position = Some(gpui::Position::Absolute);
            }
            target.inset.top = dimension_length(&style.inset.top, basis);
            target.inset.right = dimension_length(&style.inset.right, basis);
            target.inset.bottom = dimension_length(&style.inset.bottom, basis);
            target.inset.left = dimension_length(&style.inset.left, basis);
        }
        if style.display == css::Display::TableCell {
            target.flex_grow = Some(1.);
            target.flex_shrink = Some(1.);
            target.flex_basis = Some(relative(0.).into());
        } else {
            target.flex_grow = Some(style.flex_grow);
            target.flex_shrink = Some(style.flex_shrink);
            target.flex_basis = dimension_length(&style.flex_basis, basis);
        }
        target.align_self = item_alignment(style.align_self);
        let background = style.background_color;
        element
            .when(background.a > 0., |element| {
                element.bg(Hsla::from(background))
            })
            .when(style.opacity < 1., |element| element.opacity(style.opacity))
            // Hidden elements show faded, so they can still be selected.
            .when(
                self.show_hidden && (!style.visible || style.opacity < 0.05),
                |element| element.opacity(0.35),
            )
            .when(!self.show_hidden && !style.visible, |element| {
                element.opacity(0.)
            })
            .text_color(Hsla::from(style.color))
            .font_family(self.font_family(&style.font_family, cx))
            .text_size(px(style.font_size))
            .font_weight(FontWeight(style.font_weight))
            .line_height(px(style.line_height_pixels()))
            .when(style.italic, |element| element.italic())
            .when(style.decorations.underline, |element| element.underline())
            .when(style.decorations.line_through, |element| {
                element.line_through()
            })
            .when(
                matches!(
                    style.white_space,
                    css::WhiteSpace::NoWrap | css::WhiteSpace::Pre
                ),
                |element| element.whitespace_nowrap(),
            )
            .text_align(match style.text_align {
                css::TextAlign::Center => gpui::TextAlign::Center,
                css::TextAlign::Right => gpui::TextAlign::Right,
                css::TextAlign::Left | css::TextAlign::Justify => gpui::TextAlign::Left,
            })
    }

    fn is_list_item(&self, node: &Node) -> bool {
        self.element_style(node)
            .is_some_and(|style| style.display == css::Display::ListItem)
    }

    /// Whether the node runs in a line with the text around it.
    fn is_inline_level(&self, node: &Node) -> bool {
        if let Some(style) = self.element_style(node) {
            return style.display.is_inline_level();
        }
        // The view a layout yields to is laid out as a block of its own.
        if self.drawing_layout.get() && is_yield(node) {
            return false;
        }
        match &node.kind {
            NodeKind::Text(_) | NodeKind::Code(_) | NodeKind::Comment(_) => true,
            NodeKind::Output(_) => {
                node.helper()
                    .and_then(|call| call.spec().map(|spec| spec.look))
                    != Some(Look::Render)
            }
            _ => false,
        }
    }

    /// The nodes in the element `flow.parent` styles, laid out as its
    /// display lays out its content.
    fn render_children(
        &self,
        nodes: &[Node],
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match flow.parent.display {
            css::Display::Flex | css::Display::InlineFlex | css::Display::TableRow => {
                self.render_flex_items(nodes, flow, cx)
            }
            css::Display::Grid | css::Display::InlineGrid => {
                self.render_grid_items(nodes, flow, cx)
            }
            css::Display::Inline => {
                let mut ordinal = 0;
                let mut elements = Vec::new();
                for node in nodes {
                    if self.is_list_item(node) {
                        ordinal += 1;
                    }
                    elements.push(self.render_node(node, flow, ordinal, cx));
                }
                elements
            }
            _ => self.render_lines(nodes, flow, |this, node| this.is_inline_level(node), cx),
        }
    }

    /// The nodes one under another, with those `in_line` says run in a line
    /// side by side in line boxes, as a block lays out its content.
    fn render_lines(
        &self,
        nodes: &[Node],
        flow: Flow,
        in_line: impl Fn(&Self, &Node) -> bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        let mut line = Vec::new();
        let mut ordinal = 0;
        for node in nodes {
            if self.is_list_item(node) {
                ordinal += 1;
            }
            let element = self.render_node(node, flow, ordinal, cx);
            if in_line(self, node) {
                line.push(element);
            } else {
                if !line.is_empty() {
                    elements.push(
                        inline_row(flow.parent, div())
                            .children(std::mem::take(&mut line))
                            .into_any_element(),
                    );
                }
                elements.push(element);
            }
        }
        if !line.is_empty() {
            elements.push(
                inline_row(flow.parent, div())
                    .children(line)
                    .into_any_element(),
            );
        }
        elements
    }

    /// Each element a flex item, with the text and Ruby between them laid
    /// out together as one, as a flex container lays out its content.
    fn render_flex_items(
        &self,
        nodes: &[Node],
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.render_lines(
            nodes,
            flow,
            |this, node| {
                this.element_style(node).is_none()
                    && !matches!(node.kind, NodeKind::Block { .. } | NodeKind::Branch(_))
                    && !(this.drawing_layout.get() && is_yield(node))
            },
            cx,
        )
    }

    /// Each node a grid item, placed as its style places it.
    fn render_grid_items(
        &self,
        nodes: &[Node],
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let plan = grid_plan(flow.parent, flow.width);
        let mut ordinal = 0;
        let mut elements = Vec::new();
        for node in nodes {
            if self.is_list_item(node) {
                ordinal += 1;
            }
            let style = self.element_style(node);
            let element = match plan {
                GridPlan::Centered(width) => {
                    let full = style.is_some_and(spans_every_column);
                    let width = if full {
                        flow.width
                    } else {
                        width.min(flow.width)
                    };
                    let element = self.render_node(node, Flow { width, ..flow }, ordinal, cx);
                    div().w(px(width)).max_w_full().mx_auto().child(element)
                }
                GridPlan::Columns(columns) => {
                    let width = flow.width / f32::from(columns);
                    let element = self.render_node(node, Flow { width, ..flow }, ordinal, cx);
                    place_in_grid(div().min_w_0(), style, columns).child(element)
                }
            };
            elements.push(element.into_any_element());
        }
        elements
    }

    fn render_node(
        &self,
        node: &Node,
        flow: Flow,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawing_layout = self.drawing_layout.get();
        if drawing_layout && is_yield(node) {
            self.drawing_layout.set(false);
            let view = layout_box(flow.parent, flow.width, div())
                .w_full()
                .children(self.render_children(self.nodes(), flow, cx))
                .into_any_element();
            self.drawing_layout.set(true);
            return view;
        }
        if let Some(style) = self.element_style(node) {
            return self.render_element(node, style, flow, ordinal, cx);
        }
        // Code and comments put nothing on the page, as Visual Studio hides
        // non-visual controls.
        if (drawing_layout || !self.show_hidden)
            && matches!(node.kind, NodeKind::Code(_) | NodeKind::Comment(_))
        {
            return div().into_any_element();
        }
        match &node.kind {
            NodeKind::Text(text) => {
                let text = transform_text(text, flow.parent.text_transform);
                self.frame(node, div().child(text), false, cx)
            }
            NodeKind::Comment(text) => {
                let label = Label::new(shorten(text.trim(), 80))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .italic()
                    .buffer_font(cx);
                self.frame(node, div().child(label), false, cx)
            }
            NodeKind::Code(ruby) => {
                let label = Label::new(format!("<% {} %>", shorten(&ruby.code, 80)))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .buffer_font(cx);
                self.frame(node, div().child(label), false, cx)
            }
            NodeKind::Output(ruby) => self.render_ruby_output(node, ruby, cx),
            NodeKind::Block { ruby, .. } => self.render_logic(node, ruby, flow, cx),
            NodeKind::Branch(ruby) => self.render_branch(node, ruby, flow, cx),
            // An element has a style once the page is styled, which it is
            // before it's drawn.
            NodeKind::Element { .. } => {
                let children = self.render_children(&node.children, flow, cx);
                self.frame(node, div().children(children), true, cx)
            }
        }
    }

    fn render_element(
        &self,
        node: &Node,
        style: &css::ComputedStyle,
        flow: Flow,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawing_layout = self.drawing_layout.get();
        if style.display == css::Display::None {
            if drawing_layout || !self.show_hidden {
                return div().into_any_element();
            }
            return self.render_hidden(node, cx);
        }
        if node.tag().as_deref() == Some("br") {
            return self.frame(node, div().w_full().h(px(0.)), false, cx);
        }
        let inner = Flow {
            parent: style,
            width: content_width(style, flow.width),
        };
        let element = self.styled_box(style, flow.width, cx);
        let element = match control_of(node) {
            Some(control) => self.render_control(element, control, node, inner, flow.width, cx),
            None => {
                // An empty element would have no size to select it or drop
                // components into by.
                let empty = self.show_hidden
                    && !drawing_layout
                    && node.children.is_empty()
                    && node.inner.is_some()
                    && style.height == css::Dimension::Auto
                    && style.min_height == css::Dimension::Auto;
                let inline = style.display.is_inline_level();
                let colors = cx.theme().colors().clone();
                element
                    .children(self.render_children(&node.children, inner, cx))
                    .when(empty, |element| {
                        element
                            .when(!inline, |element| element.min_h(px(24.)))
                            .when(inline, |element| {
                                element.min_w(px(16.)).min_h(px(style.line_height_pixels()))
                            })
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .border_1()
                                    .border_dashed()
                                    .border_color(colors.border_variant),
                            )
                    })
            }
        };
        let start = node.range.start;
        let pointed =
            !drawing_layout && (self.selected == Some(start) || self.hovered == Some(start));
        let element = if self.show_box_model && pointed && !cx.has_active_drag() {
            element.children(box_model_overlay(style, flow.width, cx))
        } else {
            element
        };
        let element = match list_marker(style, ordinal) {
            Some(marker) => element.child(
                div()
                    .absolute()
                    .top_0()
                    .right(relative(1.))
                    .pr(px(style.font_size * 0.5))
                    .whitespace_nowrap()
                    .child(marker),
            ),
            None => element,
        };
        self.frame(node, element, true, cx)
    }

    /// The control or text the element shows in its box, as a browser draws
    /// it, for an element laid out in a box `basis` pixels wide.
    fn render_control(
        &self,
        element: Div,
        control: Control,
        node: &Node,
        inner: Flow,
        basis: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let style = inner.parent;
        let color = Hsla::from(style.color);
        let (frame_x, frame_y) = frame_size(style, basis);
        let no_border = [
            &style.border.top,
            &style.border.right,
            &style.border.bottom,
            &style.border.left,
        ]
        .iter()
        .all(|side| side.width == 0.);
        match control {
            Control::Field {
                text,
                placeholder,
                lines,
                chevron,
            } => {
                let auto_width = style.width == css::Dimension::Auto;
                let content = div()
                    .flex_grow_1()
                    .flex_shrink_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(lines == 1, |content| content.whitespace_nowrap())
                    .when(placeholder, |content| {
                        content.text_color(color.opacity(0.5))
                    })
                    .child(text);
                element
                    .flex()
                    .flex_row()
                    .gap_x(px(4.))
                    .when(lines == 1, |element| element.items_center())
                    .when(lines > 1, |element| element.items_start())
                    // A field's width, with no CSS width, is about twenty
                    // characters, as a browser's is.
                    .when(auto_width && !chevron, |element| {
                        element.w(px(style.font_size * 11. + frame_x))
                    })
                    .when(auto_width && chevron, |element| {
                        element.min_w(px(style.font_size * 4. + frame_x))
                    })
                    .when(
                        lines > 1 && style.height == css::Dimension::Auto,
                        |element| {
                            element.h(px(lines as f32 * style.line_height_pixels() + frame_y))
                        },
                    )
                    .child(content)
                    .when(chevron, |element| {
                        element.child(
                            Icon::new(IconName::ChevronDown)
                                .size(IconSize::XSmall)
                                .color(Color::Custom(color)),
                        )
                    })
            }
            Control::Check { round, checked } => {
                let fill = if style.background_color.a > 0. {
                    style.background_color
                } else if checked {
                    css::system_color("accentcolor", style.dark)
                } else {
                    css::system_color("field", style.dark)
                };
                let mark = css::system_color("canvas", style.dark);
                // A browser draws a check box its own size, whatever its
                // padding.
                element
                    .p_0()
                    .size(px(13.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(Hsla::from(fill))
                    .when(no_border, |element| {
                        element.border_1().border_color(color.opacity(0.55))
                    })
                    .when(round, |element| element.rounded_full())
                    .when(checked && !round, |element| {
                        element.child(
                            Icon::new(IconName::Check)
                                .size(IconSize::XSmall)
                                .color(Color::Custom(mark.into())),
                        )
                    })
                    .when(checked && round, |element| {
                        element.child(div().size(px(5.)).rounded_full().bg(Hsla::from(mark)))
                    })
            }
            Control::Button(text) => {
                let element = element
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .whitespace_nowrap();
                match text {
                    Some(text) => element.child(transform_text(&text, style.text_transform)),
                    None => element.children(self.render_children(&node.children, inner, cx)),
                }
            }
            Control::Image(text) => {
                let sized =
                    style.width != css::Dimension::Auto || style.height != css::Dimension::Auto;
                element
                    .when(!sized, |element| element.w(px(120.)).h(px(72.)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .overflow_hidden()
                    .when(no_border, |element| {
                        element
                            .border_1()
                            .border_dashed()
                            .border_color(color.opacity(0.35))
                    })
                    .child(
                        Icon::new(IconName::Image)
                            .size(IconSize::Small)
                            .color(Color::Custom(color.opacity(0.5))),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(color.opacity(0.6))
                            .whitespace_nowrap()
                            .child(shorten(&text, 24)),
                    )
            }
            Control::Text(text) => element.child(transform_text(&text, style.text_transform)),
        }
    }

    /// A node the page doesn't show, as `display: none` hides `<head>` and
    /// hidden fields: its name as a chip, so it can still be selected, with
    /// those of the nodes in it.
    fn render_hidden(&self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let children = node
            .children
            .iter()
            .filter(|child| !matches!(child.kind, NodeKind::Text(_)))
            .map(|child| self.render_hidden(child, cx))
            .collect::<Vec<_>>();
        let element = h_flex()
            .flex_wrap()
            .gap_1()
            .py_0p5()
            .child(self.chip(node_label(node), cx))
            .children(children);
        self.frame(node, element, false, cx)
    }

    /// Ruby whose output the page can't know until it runs: its code,
    /// dimmed, where the output goes, or a partial it renders as a chip.
    fn render_ruby_output(&self, node: &Node, ruby: &Ruby, cx: &mut Context<Self>) -> AnyElement {
        let renders = node
            .helper()
            .and_then(|call| call.spec().map(|spec| spec.look))
            == Some(Look::Render);
        let element = if renders {
            div().child(self.chip(shorten(&ruby.code, 80), cx))
        } else {
            div().opacity(0.55).child(shorten(&ruby.code, 60))
        };
        self.frame(node, element, renders, cx)
    }

    /// Ruby that decides whether or how often its nodes show, such as `if`
    /// or `each`: a rail down their side, captioned with its Ruby, by them
    /// laid out as the element they're in lays out its content.
    fn render_logic(
        &self,
        node: &Node,
        ruby: &Ruby,
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let content = layout_box(flow.parent, flow.width, div())
            .children(self.render_children(&node.children, flow, cx))
            .when(node.children.is_empty(), |content| {
                content.child(
                    Label::new("Drop components here")
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                )
            });
        let element = div()
            .pl_1()
            .border_l_1()
            .border_color(colors.text_accent.opacity(0.45))
            .child(
                div()
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .child(self.caption(block_caption(&ruby.code), cx)),
            )
            .child(content);
        self.frame(node, element, true, cx)
    }

    /// A clause of a block, such as `<% else %>`, over its nodes.
    fn render_branch(
        &self,
        node: &Node,
        ruby: &Ruby,
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let header = h_flex()
            .w_full()
            .h(px(14.))
            .gap_1()
            .child(
                Label::new(ruby.code.clone())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .buffer_font(cx),
            )
            .child(div().flex_1().h(px(1.)).bg(colors.border_variant));
        let content = layout_box(flow.parent, flow.width, div()).children(self.render_children(
            &node.children,
            flow,
            cx,
        ));
        self.frame(node, div().child(header).child(content), false, cx)
    }

    /// The node's box, made selectable, draggable and a drop target. Its
    /// outline and its `badge` are drawn over it, so they don't move it.
    fn frame(&self, node: &Node, element: Div, badge: bool, cx: &mut Context<Self>) -> AnyElement {
        // The layout's nodes can't be selected or dropped on; what's beside
        // the view is dimmed, so the view stands out.
        if self.drawing_layout.get() {
            return element
                .when(!contains_yield(node), |element| element.opacity(0.45))
                .into_any_element();
        }
        let colors = cx.theme().colors().clone();
        let start = node.range.start;
        let selected = self.is_selected(start);
        let dragging = cx.has_active_drag();
        let hovered = !dragging && self.hovered == Some(start);
        let target = self
            .drop_target
            .filter(|target| dragging && target.node == start);
        let accepts_inside = node.inner.is_some();
        let branch = matches!(node.kind, NodeKind::Branch(_));
        let designer = cx.entity_id();
        let label = SharedString::from(node_label(node));
        // The tag shows on the frame's edge, as in a browser's inspector,
        // for the element pointed at and the one selected. It's painted
        // after everything else, or the frame's own border and the boxes
        // around it would be drawn over it.
        let smart_tag = badge
            && self.selected == Some(start)
            && self.also_selected.is_empty()
            && !dragging
            && has_smart_tag(&ancestry(self.nodes(), start));
        // A deferred element paints over the whole window, modals included,
        // so the tag isn't shown while one is open.
        let modal_open = self
            .workspace
            .upgrade()
            .is_some_and(|workspace| workspace.read(cx).is_modal_open(cx));
        let badge = (badge && (selected || hovered) && !dragging && !modal_open).then(|| {
            deferred(
                h_flex()
                    .absolute()
                    .top(px(-9.))
                    .left(px(6.))
                    .gap_0p5()
                    .px_1()
                    .rounded_sm()
                    .when(selected, |badge| badge.bg(colors.text_accent))
                    .when(!selected, |badge| {
                        badge
                            .bg(colors.elevated_surface_background)
                            .border_1()
                            .border_color(colors.border_variant)
                    })
                    .child(
                        Label::new(shorten(&label, 32))
                            .size(LabelSize::XSmall)
                            .buffer_font(cx)
                            .color(if selected {
                                Color::Custom(colors.editor_background)
                            } else {
                                Color::Muted
                            }),
                    )
                    .when(smart_tag, |badge| {
                        badge.child(
                            div()
                                .id(("erb-smart-tag", start))
                                .rounded_xs()
                                .cursor_pointer()
                                .hover(|button| button.bg(colors.editor_background.opacity(0.25)))
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(IconSize::XSmall)
                                        .color(Color::Custom(colors.editor_background)),
                                )
                                .tooltip(Tooltip::text("Tasks"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.deploy_smart_tag(start, event.position, window, cx);
                                    }),
                                ),
                        )
                    }),
            )
        });
        let inside = target.is_some_and(|target| target.placement == Placement::Inside);
        let outline = (selected || hovered || inside).then(|| {
            div()
                .absolute()
                .inset_0()
                .border_1()
                .border_color(if selected || inside {
                    colors.text_accent
                } else {
                    colors.text_accent.opacity(0.45)
                })
                .when(inside, |outline| outline.bg(colors.drop_target_background))
        });
        element
            .id(("erb-node", start))
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                // The innermost node under the pointer hears the move first.
                cx.stop_propagation();
                if this.hovered != Some(start) {
                    this.hovered = Some(start);
                    cx.notify();
                }
            }))
            .children(outline)
            .children(badge)
            .when_some(
                target.filter(|target| target.placement != Placement::Inside),
                |frame, target| {
                    frame.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(colors.text_accent)
                            .when(target.placement == Placement::After, |line| line.bottom_0())
                            .when(target.placement == Placement::Before, |line| line.top_0()),
                    )
                },
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                window.focus(&this.focus_handle, cx);
                if adds_to_selection(event, cx) {
                    this.toggle_selected(start, window, cx);
                    return;
                }
                this.select(Some(start), window, cx);
                if event.click_count() >= 2 {
                    this.open_on_double_click(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.deploy_context_menu(start, event.position, window, cx);
                }),
            )
            .when(node.stands_alone(), |frame| {
                frame.on_drag(
                    DesignerDrag {
                        designer,
                        source: DragSource::Node(start),
                    },
                    move |_, _, _, cx| {
                        cx.new(|_| DragPreview {
                            label: label.clone(),
                        })
                    },
                )
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DesignerDrag>, _, cx| {
                    let dragged = event.drag(cx).clone();
                    this.drag_over(dragged, start, accepts_inside, branch, event, cx);
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedText>, _, cx| {
                    let dragged = palette_drag(event.drag(cx));
                    this.drag_over(dragged, start, accepts_inside, branch, event, cx);
                }),
            )
            .on_drop(cx.listener(|this, dragged: &DesignerDrag, window, cx| {
                this.drop_dragged(dragged, window, cx)
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedText, window, cx| {
                this.drop_dragged(&palette_drag(dragged), window, cx)
            }))
            .into_any_element()
    }

    /// Makes the node starting at `start` the drop target of a drag over it,
    /// before, after or in it by where the pointer is.
    fn drag_over<T>(
        &mut self,
        dragged: DesignerDrag,
        start: usize,
        accepts_inside: bool,
        branch: bool,
        event: &DragMoveEvent<T>,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        if !event.bounds.contains(&position) || dragged.designer != cx.entity_id() {
            return;
        }
        let height = event.bounds.size.height;
        let offset = position.y - event.bounds.origin.y;
        let placement = if branch {
            Placement::Inside
        } else if accepts_inside {
            let edge = (height * 0.25).min(px(12.));
            if offset < edge {
                Placement::Before
            } else if offset > height - edge {
                Placement::After
            } else {
                Placement::Inside
            }
        } else if offset < height / 2. {
            Placement::Before
        } else {
            Placement::After
        };
        let target = DropTarget {
            node: start,
            placement,
        };
        if self.can_drop(dragged.source, target) {
            self.drop_candidate = Some(target);
        }
    }

    fn caption(&self, text: String, cx: &App) -> AnyElement {
        Label::new(shorten(&text, 60))
            .size(LabelSize::XSmall)
            .color(Color::Muted)
            .buffer_font(cx)
            .into_any_element()
    }

    /// A node shown by name, as Ruby that renders a partial and the nodes
    /// the page hides are.
    fn chip(&self, text: String, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        h_flex()
            .max_w(px(360.))
            .px_1()
            .rounded_sm()
            .bg(colors.element_background)
            .child(
                Label::new(text)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .buffer_font(cx)
                    .truncate(),
            )
            .into_any_element()
    }

    // Rendering: the inspector

    /// A button next to the class field that lists the stylesheets' classes
    /// by name, to add to the element or take off it.
    fn render_class_picker(
        &self,
        current: &str,
        classes: &[(String, Vec<css::Rule>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = current.split_whitespace().collect::<Vec<_>>();
        let entries = classes
            .iter()
            .map(|(class, _)| (class.clone(), current.contains(&class.as_str())))
            .collect::<Vec<_>>();
        let designer = cx.weak_entity();
        PopoverMenu::new("erb-class-picker")
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let entries = entries.clone();
                let designer = designer.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    if entries.is_empty() {
                        return menu.label("No classes in the page's stylesheets.");
                    }
                    for (class, applied) in entries {
                        let designer = designer.clone();
                        let label = format!(".{class}");
                        menu = menu.custom_entry(
                            move |_, cx| {
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .justify_between()
                                    .child(
                                        Label::new(label.clone())
                                            .size(LabelSize::Small)
                                            .buffer_font(cx),
                                    )
                                    .when(applied, |entry| {
                                        entry.child(
                                            Icon::new(IconName::Check)
                                                .size(IconSize::Small)
                                                .color(Color::Accent),
                                        )
                                    })
                                    .into_any_element()
                            },
                            move |window, cx| {
                                designer
                                    .update(cx, |this, cx| {
                                        this.toggle_selected_class(&class, window, cx)
                                    })
                                    .log_err();
                            },
                        );
                    }
                    menu
                }))
            }))
            .trigger_with_tooltip(
                IconButton::new("erb-class-picker-button", IconName::ChevronDown)
                    .icon_size(IconSize::Small),
                Tooltip::text("Pick classes from the stylesheets"),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// What the app has that a property of the selected node names: the
    /// columns for a form field, the routes for a link's path, the partials
    /// for a `render`, the Stimulus controllers, the fields for a label.
    fn app_choices(&self, property: &Property, cx: &App) -> Vec<Choice> {
        let Some(node) = self.selected_node() else {
            return Vec::new();
        };
        let text = |items: Vec<String>| items.into_iter().map(Choice::Text).collect::<Vec<_>>();
        let attribute_name = match &property.target {
            PropertyTarget::Attribute(name)
            | PropertyTarget::Argument(ArgumentSlot::Keyword(name)) => Some(name.as_str()),
            _ => None,
        };
        if let Some(name) = attribute_name {
            let scope = stimulus_scope(&ancestry(self.nodes(), node.range.start));
            let controllers = scope
                .iter()
                .filter_map(|identifier| self.facts.stimulus_controller(identifier));
            if name == "data-action" {
                let tag = node
                    .tag()
                    .or_else(|| {
                        let call = node.helper()?;
                        let look = call.spec()?.look;
                        Some(helper_tag(&call, look))
                    })
                    .unwrap_or_default();
                return text(
                    controllers
                        .flat_map(|controller| stimulus_actions(&tag, controller))
                        .collect(),
                );
            }
            if let Some(identifier) = name
                .strip_prefix("data-")
                .and_then(|rest| rest.strip_suffix("-target"))
                && let Some(controller) = self.facts.stimulus_controller(identifier)
            {
                return text(controller.targets.clone());
            }
        }
        match &property.target {
            PropertyTarget::Attribute(name) if name == "data-controller" => text(
                self.facts
                    .items(project_facts::Source::StimulusControllers)
                    .iter()
                    .map(|name| choices::stimulus_identifier(name))
                    .collect(),
            ),
            PropertyTarget::Argument(ArgumentSlot::Keyword(name)) if name == "data-controller" => {
                text(
                    self.facts
                        .items(project_facts::Source::StimulusControllers)
                        .iter()
                        .map(|name| choices::stimulus_identifier(name))
                        .collect(),
                )
            }
            PropertyTarget::Attribute(name)
                if name == "for" && node.tag().as_deref() == Some("label") =>
            {
                text(choices::field_ids(self.nodes()))
            }
            PropertyTarget::Argument(ArgumentSlot::Keyword(name)) if name == "partial" => {
                self.partial_choices(cx)
            }
            PropertyTarget::Argument(ArgumentSlot::Positional(index)) => {
                let Some(call) = node.helper() else {
                    return Vec::new();
                };
                let Some(spec) = call.spec() else {
                    return Vec::new();
                };
                match spec.arguments.get(*index).copied() {
                    Some("Path") => self.routes.iter().cloned().map(Choice::Ruby).collect(),
                    Some("Partial") => self.partial_choices(cx),
                    Some("Field") if call.receiver.is_some() => {
                        let ancestors = ancestry(self.nodes(), node.range.start);
                        let Some(model) = ancestors
                            .iter()
                            .rev()
                            .find_map(|node| smart_tags::form_parts(node))
                            .and_then(|(_, model)| model)
                        else {
                            return Vec::new();
                        };
                        let class = camelize(&singularize(model.trim_start_matches('@')));
                        self.facts
                            .columns_of_model(&class)
                            .into_iter()
                            .filter(|column| !COLUMNS_WITHOUT_FIELDS.contains(&column.as_str()))
                            .map(|column| Choice::Ruby(format!(":{column}")))
                            .collect()
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn partial_choices(&self, cx: &App) -> Vec<Choice> {
        let view_path = self.view_path(cx);
        let folder = view_path
            .as_deref()
            .and_then(|path| path.split_once("app/views/"))
            .and_then(|(_, path)| path.rsplit_once('/'))
            .map(|(folder, _)| folder.to_string());
        self.facts
            .items(project_facts::Source::Partials)
            .iter()
            .map(|partial| Choice::Text(choices::partial_reference(partial, folder.as_deref())))
            .collect()
    }

    /// Sets the property of `target` to `choice`, written as its kind of
    /// value is: text quoted in Ruby, and Ruby put in ERB in an attribute.
    fn write_choice(
        &mut self,
        target: &PropertyTarget,
        choice: &Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.as_ref() == Some(target) {
            self.stop_editing(window, cx);
        } else {
            self.commit_editing(window, cx);
        }
        let Some(node) = self.selected_node() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let edit = match (target, choice) {
            (PropertyTarget::Argument(slot), Choice::Text(value)) => node
                .helper()
                .and_then(|call| set_argument(&call, slot, &ruby_string(value))),
            (PropertyTarget::Argument(slot), Choice::Ruby(code)) => node
                .helper()
                .and_then(|call| set_argument(&call, slot, code)),
            (PropertyTarget::Attribute(name), Choice::Text(value)) => {
                set_attribute(&text, node, name, value)
            }
            (PropertyTarget::Attribute(name), Choice::Ruby(code)) => {
                set_attribute(&text, node, name, &format!("<%= {code} %>"))
            }
            _ => None,
        };
        if let Some(edit) = edit {
            self.apply_property_edit(edit, window, cx);
        }
    }

    /// A button next to a field that lists what the app has that it names.
    fn render_app_choices(
        &self,
        target: &PropertyTarget,
        id: usize,
        choices: Vec<Choice>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = target.clone();
        PopoverMenu::new(("erb-app-choices", id))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let target = target.clone();
                let choices = choices.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for choice in choices {
                        let designer = designer.clone();
                        let target = target.clone();
                        let label = match &choice {
                            Choice::Text(text) | Choice::Ruby(text) => text.clone(),
                        };
                        menu = menu.entry(label, None, move |window, cx| {
                            designer
                                .update(cx, |this, cx| {
                                    this.write_choice(&target, &choice, window, cx)
                                })
                                .log_err();
                        });
                    }
                    menu
                }))
            }))
            .trigger(
                IconButton::new(("erb-app-choices-button", id), IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// The swatch of a color property, which opens the color picker.
    fn render_color_picker(
        &self,
        target: &PropertyTarget,
        id: usize,
        value: &str,
        color: Option<Hsla>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let designer = cx.weak_entity();
        let target = target.clone();
        let value = value.to_string();
        let page_colors = self.page_colors();
        PopoverMenu::new(("erb-color-picker", id))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let on_pick: Rc<dyn Fn(String, &mut Window, &mut App)> = Rc::new({
                    let designer = designer.clone();
                    let target = target.clone();
                    move |value, window, cx| {
                        designer
                            .update(cx, |this, cx| {
                                this.set_property(&target, &value, window, cx)
                            })
                            .log_err();
                    }
                });
                Some(cx.new(|cx| {
                    ColorPicker::new(&value, color, page_colors.clone(), on_pick, window, cx)
                }))
            }))
            .trigger(
                ButtonLike::new(("erb-color-swatch", id))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(colors.border)
                            .when_some(color, |swatch, color| swatch.bg(color)),
                    )
                    .tooltip(Tooltip::text("Pick a Color")),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// The custom properties the page's stylesheets set to a color.
    fn page_colors(&self) -> Vec<(String, Hsla)> {
        self.page_styles
            .set
            .custom_properties()
            .into_iter()
            .filter_map(|(name, value)| Some((name, css::parse_color(&value)?)))
            .collect()
    }

    /// The color a property's value gives, looking a `var()` up among the
    /// page's colors.
    fn resolve_color(&self, value: &str) -> Option<Hsla> {
        let value = value.trim();
        if let Some(inside) = value
            .strip_prefix("var(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            let name = inside.split(',').next()?.trim();
            return self
                .page_colors()
                .into_iter()
                .find(|(variable, _)| variable == name)
                .map(|(_, color)| color);
        }
        css::parse_color(value)
    }

    /// The button of a property that places things, such as
    /// `justify-content`, which shows each of its values as a diagram.
    fn render_layout_picker(
        &self,
        property: &Property,
        name: &str,
        id: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = property.target.clone();
        let options = property.kind.choices();
        let current = property.value.clone();
        let name = name.to_string();
        PopoverMenu::new(("erb-layout-picker", id))
            .menu(dismissed_alone(cx.weak_entity(), move |_, cx| {
                let on_pick: Rc<dyn Fn(String, &mut Window, &mut App)> = Rc::new({
                    let designer = designer.clone();
                    let target = target.clone();
                    move |value, window, cx| {
                        designer
                            .update(cx, |this, cx| {
                                this.set_property(&target, &value, window, cx)
                            })
                            .log_err();
                    }
                });
                Some(cx.new(|cx| LayoutPicker::new(&name, options, &current, on_pick, cx)))
            }))
            .trigger(
                IconButton::new(("erb-layout-picker-button", id), IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// A button next to a field that lists the values it's usually set to.
    fn render_choices(
        &self,
        target: &PropertyTarget,
        id: usize,
        options: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = target.clone();
        PopoverMenu::new(("erb-choices", id))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let target = target.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for option in options {
                        let designer = designer.clone();
                        let target = target.clone();
                        menu = menu.entry(*option, None, move |window, cx| {
                            designer
                                .update(cx, |this, cx| {
                                    this.set_property(&target, option, window, cx)
                                })
                                .log_err();
                        });
                    }
                    menu
                }))
            }))
            .trigger(
                IconButton::new(("erb-choices-button", id), IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// A row of the inspector's property grid: the property's name, and the
    /// field that edits its value, with what helps fill it in after it.
    fn grid_row(
        &self,
        label: AnyElement,
        value: AnyElement,
        trailing: Vec<AnyElement>,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        h_flex()
            .w_full()
            .min_h(px(28.))
            .child(self.label_cell(
                "erb-addition-label".into(),
                label,
                focused,
                None,
                RowNesting::child(1),
                cx,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .child(div().flex_1().min_w_0().text_sm().child(value))
                    .children(trailing),
            )
    }

    /// The name cell of a row of the inspector, as wide as the names column,
    /// with the strip on its right edge that drags to resize the column and
    /// puts it back on a double click. A name cut short shows whole in
    /// `tooltip`.
    fn label_cell(
        &self,
        id: ElementId,
        label: AnyElement,
        highlighted: bool,
        tooltip: Option<SharedString>,
        nesting: RowNesting,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        // Every name leaves room for an arrow, so the names line up whether
        // a row opens or not.
        let expander = match nesting.expander {
            Some((key, open)) => div()
                .id(SharedString::from(format!("erb-expand-{key}")))
                .flex_none()
                .w(px(14.))
                .cursor_pointer()
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.group_choices.insert(key, !open);
                    cx.notify();
                }))
                .into_any_element(),
            None => div().flex_none().w(px(14.)).into_any_element(),
        };
        let handle = div()
            .id("erb-label-resize")
            .absolute()
            .top_0()
            .right(-RESIZE_HANDLE_WIDTH / 2.)
            .h_full()
            .w(RESIZE_HANDLE_WIDTH)
            .cursor_col_resize()
            .on_drag(DraggedLabelEdge, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| DraggedLabelEdge)
            })
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                // The row under the strip isn't opened by resizing.
                cx.stop_propagation();
                if event.click_count() == 2 {
                    this.label_width = LABEL_WIDTH;
                    cx.notify();
                }
            }));
        h_flex()
            .id(id)
            .relative()
            .flex_none()
            .w(self.label_width)
            .self_stretch()
            .pl(px(4. + 12. * nesting.depth as f32))
            .pr_2()
            .border_r_1()
            .border_color(colors.border_variant)
            .when(highlighted, |cell| cell.bg(colors.ghost_element_selected))
            .when_some(tooltip, |cell, tooltip| {
                cell.tooltip(Tooltip::text(tooltip))
            })
            .child(expander)
            .child(div().flex_1().min_w_0().child(label))
            .child(handle)
            .into_any_element()
    }

    /// Resizes the inspector's names column so it ends at `x`, within
    /// `bounds`, the designer's.
    fn resize_label_column(
        &mut self,
        x: Pixels,
        bounds: gpui::Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        // The column starts past the inspector's padding and the table's
        // border.
        let start = bounds.left() + px(9.);
        let widest = (self.inspector_width - px(120.)).max(MIN_LABEL_WIDTH);
        self.label_width = (x - start).clamp(MIN_LABEL_WIDTH, widest);
        cx.notify();
    }

    /// Rows in a bordered table, with a line between each.
    fn grid(&self, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.editor_background)
            .overflow_hidden()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .w_full()
                    .when(index > 0, |cell| {
                        cell.border_t_1().border_color(colors.border_variant)
                    })
                    .child(row)
            }))
            .into_any_element()
    }

    /// The field a value is typed in, in the size and font its value is
    /// shown in, so the row doesn't change as it opens: the input's own
    /// drawing is in a larger size.
    fn render_property_editor(
        &self,
        as_text: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input_editor = self.property_editor.read(cx).editor().clone();
        let Some(editor) = input_editor
            .as_any()
            .downcast_ref::<Entity<Editor>>()
            .cloned()
        else {
            return input_editor.render(window, cx);
        };
        let settings = <theme_settings::ThemeSettings as settings::Settings>::get_global(cx);
        let font = if as_text {
            settings.ui_font.clone()
        } else {
            settings.buffer_font.clone()
        };
        let colors = cx.theme().colors();
        let style = EditorStyle {
            background: colors.ghost_element_background,
            local_player: cx.theme().players().local(),
            syntax: cx.theme().syntax().clone(),
            text: gpui::TextStyle {
                font_family: font.family,
                font_features: font.features,
                font_fallbacks: font.fallbacks,
                font_weight: font.weight,
                font_size: TextSize::Small.rems(cx).into(),
                line_height: relative(1.2),
                color: colors.text,
                ..Default::default()
            },
            ..Default::default()
        };
        EditorElement::new(&editor, style).into_any_element()
    }

    /// The row of the property at `index` of the inspector: its value as
    /// text, which a click opens to type in; a check box for an option
    /// that's on or off; and a list of the values it usually takes.
    fn property_row(
        &self,
        index: usize,
        property: &Property,
        classes: &[(String, Vec<css::Rule>)],
        applied: &[css::Applied],
        nesting: RowNesting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let editing = self.editing.as_ref() == Some(&property.target);
        // An unset CSS property shows what the stylesheets give it.
        let inherited = match &property.target {
            PropertyTarget::Style(name) if property.value.is_empty() => applied
                .iter()
                .rev()
                .find(|applied| &applied.declaration.name == name),
            _ => None,
        };
        let flag = property.is_flag();
        let target = property.target.clone();
        let value: AnyElement = if editing {
            self.render_property_editor(property.as_text, window, cx)
        } else if flag {
            let target = target.clone();
            let designer = cx.weak_entity();
            Checkbox::new(
                ("erb-flag", index),
                if property.value == "true" {
                    ToggleState::Selected
                } else {
                    ToggleState::Unselected
                },
            )
            .on_click(move |state, window, cx| {
                let value = if *state == ToggleState::Selected {
                    "true"
                } else {
                    ""
                };
                designer
                    .update(cx, |this, cx| this.set_property(&target, value, window, cx))
                    .log_err();
            })
            .into_any_element()
        } else if self
            .inspector
            .as_ref()
            .is_some_and(|inspector| inspector.mixed.contains(&property.target))
        {
            Label::new("Mixed")
                .size(LabelSize::Small)
                .color(Color::Placeholder)
                .italic()
                .into_any_element()
        } else if let Some(inherited) = inherited {
            Label::new(format!(
                "{}  ({})",
                inherited.declaration.value, inherited.selector
            ))
            .size(LabelSize::Small)
            .color(Color::Placeholder)
            .truncate()
            .into_any_element()
        } else {
            let shown = property.value.clone();
            let label = Label::new(shorten(shown.lines().next().unwrap_or(""), 80))
                .size(LabelSize::Small)
                .truncate();
            if property.as_text {
                label.into_any_element()
            } else {
                label.buffer_font(cx).into_any_element()
            }
        };
        let mut trailing = Vec::new();
        if let PropertyTarget::Style(name) = &property.target
            && is_color_property(name)
        {
            let color = self.resolve_color(&property.value).or_else(|| {
                inherited.and_then(|inherited| self.resolve_color(&inherited.declaration.value))
            });
            trailing.push(self.render_color_picker(
                &property.target,
                index,
                &property.value,
                color,
                cx,
            ));
        }
        // A data attribute the node has is taken out with its own button: one
        // the lists don't have would otherwise stay as an empty row.
        let listed = catalog::HOTWIRE_ATTRIBUTES
            .iter()
            .any(|def| property.label.as_ref() == def.name);
        let present = !property.value.is_empty() && !(flag && property.value == "false");
        if property.group == DATA_GROUP && (present || !listed) {
            let removed = property.clone();
            trailing.push(
                IconButton::new(("erb-remove-data", index), IconName::Trash)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text(format!("Remove {}", property.label)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let value = if removed.kind == Kind::Flag {
                            "false"
                        } else {
                            ""
                        };
                        this.stop_editing(window, cx);
                        this.write_property(&removed, value, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let style_name = match &property.target {
            PropertyTarget::Style(name) => Some(name.as_str()),
            _ => None,
        };
        let number = style_name.and_then(number_step);
        // A property whose value isn't one number, such as `0 auto`, can't
        // be stepped, so it's dragged and its unit changed only when it is.
        let steppable = number.is_some()
            && style_name.is_some_and(|name| stepped_value(name, &property.value, 0.).is_some());
        let app_choices = self.app_choices(property, cx);
        let images = self.image_choices(property);
        if is_class_field(property) {
            trailing.push(self.render_class_picker(&property.value, classes, cx));
        } else if !images.is_empty() {
            trailing.push(self.render_image_picker(&property.target, index, images, cx));
        } else if !app_choices.is_empty() {
            trailing.push(self.render_app_choices(&property.target, index, app_choices, cx));
        } else if style_name == Some("font-family") {
            trailing.push(self.render_font_picker(&property.target, index, cx));
        } else if style_name == Some("font-weight") {
            trailing.push(self.render_font_weight_picker(&property.target, index, cx));
        } else if let Some(name) = style_name.filter(|name| layout_picker::draws(name))
            && !property.kind.choices().is_empty()
        {
            trailing.push(self.render_layout_picker(property, name, index, cx));
        } else if !flag {
            let options = property.kind.choices();
            if !options.is_empty() {
                trailing.push(self.render_choices(&property.target, index, options, cx));
            }
        }
        if property.target == PropertyTarget::Ruby {
            trailing.push(
                IconButton::new(("erb-edit-ruby", index), IconName::Ellipsis)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text("Edit Ruby…"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_ruby_dialog(window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let group = SharedString::from(format!("erb-property-row-{index}"));
        let label = Label::new(property.label.clone())
            .size(LabelSize::Small)
            .color(if property.value.is_empty() {
                Color::Muted
            } else {
                Color::Default
            })
            .truncate();
        let label = if steppable {
            let scrubbed = property.target.clone();
            div()
                .id(("erb-scrub", index))
                .flex_1()
                .min_w_0()
                .cursor_ew_resize()
                .child(label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.start_scrub(scrubbed.clone(), event.position.x, cx);
                    }),
                )
                .on_drag(DraggedNumber, |_, _, _, cx| cx.new(|_| DraggedNumber))
                .tooltip(Tooltip::text(format!(
                    "{}: drag to change, or ↑ and ↓ while typing",
                    property.label
                )))
                .into_any_element()
        } else {
            label.into_any_element()
        };
        let value = if editing && steppable {
            self.with_number_keys(value, cx)
        } else {
            value
        };
        h_flex()
            .id(("erb-property", index))
            .group(group)
            .w_full()
            .min_h(px(26.))
            .when(!editing && !flag, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(colors.ghost_element_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_editing(target.clone(), window, cx)
                    }))
            })
            .child(self.label_cell(
                ("erb-property-label", index).into(),
                label,
                editing,
                (!steppable).then(|| property.label.clone()),
                nesting,
                cx,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .child(div().flex_1().min_w_0().text_sm().child(value))
                    .children(trailing),
            )
            .into_any_element()
    }

    /// The field of a number being typed in, where ↑ and ↓ step it, by ten
    /// with Shift. The keys are caught before the field moves its cursor.
    fn with_number_keys(&self, field: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .capture_action(
                cx.listener(|this, _: &zed_actions::editor::MoveUp, window, cx| {
                    if this.step_editing(1., window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|this, _: &zed_actions::editor::MoveDown, window, cx| {
                    if this.step_editing(-1., window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|this, _: &editor::actions::SelectUp, window, cx| {
                    if this.step_editing(10., window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|this, _: &editor::actions::SelectDown, window, cx| {
                    if this.step_editing(-10., window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .child(field)
            .into_any_element()
    }

    /// The pictures of `app/assets/images` a picture's source can be: by
    /// name for `image_tag`, and through `image_path` for an `<img>`, so the
    /// asset pipeline finds it.
    fn image_choices(&self, property: &Property) -> Vec<(Choice, String, PathBuf)> {
        let Some(node) = self.selected_node() else {
            return Vec::new();
        };
        let for_img = matches!(&property.target, PropertyTarget::Attribute(name) if name == "src")
            && node.tag().as_deref() == Some("img");
        let for_image_tag = matches!(
            property.target,
            PropertyTarget::Argument(ArgumentSlot::Positional(0))
        ) && node.helper().is_some_and(|call| call.name == "image_tag");
        if !for_img && !for_image_tag {
            return Vec::new();
        }
        self.facts
            .images()
            .iter()
            .map(|(name, path)| {
                let choice = if for_img {
                    Choice::Ruby(format!("image_path({})", ruby_string(name)))
                } else {
                    Choice::Text(name.clone())
                };
                (choice, name.clone(), path.clone())
            })
            .collect()
    }

    /// A list of the app's pictures, each with a thumbnail.
    fn render_image_picker(
        &self,
        target: &PropertyTarget,
        index: usize,
        images: Vec<(Choice, String, PathBuf)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = target.clone();
        PopoverMenu::new(("erb-image-picker", index))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let target = target.clone();
                let images = images.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, cx| {
                    let border = cx.theme().colors().border_variant;
                    for (choice, name, path) in images {
                        let designer = designer.clone();
                        let target = target.clone();
                        menu = menu.custom_entry(
                            move |_, _| {
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(28.))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(border)
                                            .overflow_hidden()
                                            .child(
                                                gpui::img(path.clone())
                                                    .size_full()
                                                    .object_fit(gpui::ObjectFit::Contain),
                                            ),
                                    )
                                    .child(Label::new(name.clone()).size(LabelSize::Small))
                                    .into_any_element()
                            },
                            move |window, cx| {
                                designer
                                    .update(cx, |this, cx| {
                                        this.write_choice(&target, &choice, window, cx)
                                    })
                                    .log_err();
                            },
                        );
                    }
                    menu
                }))
            }))
            .trigger(
                IconButton::new(("erb-image-picker-button", index), IconName::Image)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text("Pick a Picture")),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// A list of the installed fonts, each written in itself, and the
    /// generic families.
    fn render_font_picker(
        &self,
        target: &PropertyTarget,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = target.clone();
        PopoverMenu::new(("erb-font-picker", index))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let target = target.clone();
                let mut fonts = cx.text_system().all_font_names();
                fonts.sort_unstable();
                fonts.dedup();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    let generic = ["system-ui", "sans-serif", "serif", "monospace"];
                    let entries =
                        generic
                            .iter()
                            .map(|family| (family.to_string(), family.to_string(), None))
                            .chain(fonts.iter().filter(|font| !font.starts_with('.')).map(
                                |font| (font.clone(), font_family_value(font), Some(font.clone())),
                            ));
                    for (index, (label, value, font)) in entries.enumerate() {
                        if index == generic.len() {
                            menu = menu.separator();
                        }
                        let designer = designer.clone();
                        let target = target.clone();
                        menu = menu.custom_entry(
                            move |_, _| {
                                let label = Label::new(label.clone()).size(LabelSize::Small);
                                match &font {
                                    Some(font) => div()
                                        .font_family(SharedString::from(font.clone()))
                                        .child(label)
                                        .into_any_element(),
                                    None => label.into_any_element(),
                                }
                            },
                            move |window, cx| {
                                designer
                                    .update(cx, |this, cx| {
                                        this.set_property(&target, &value, window, cx)
                                    })
                                    .log_err();
                            },
                        );
                    }
                    menu
                }))
            }))
            .trigger(
                IconButton::new(("erb-font-picker-button", index), IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text("Pick a Font")),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// The weights from 100 to 900, by their names.
    fn render_font_weight_picker(
        &self,
        target: &PropertyTarget,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let designer = cx.weak_entity();
        let target = target.clone();
        PopoverMenu::new(("erb-font-weight", index))
            .menu(dismissed_alone(cx.weak_entity(), move |window, cx| {
                let designer = designer.clone();
                let target = target.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for (weight, name) in FONT_WEIGHTS {
                        let designer = designer.clone();
                        let target = target.clone();
                        menu = menu.custom_entry(
                            move |_, _| {
                                h_flex()
                                    .w_full()
                                    .gap_4()
                                    .justify_between()
                                    .child(
                                        Label::new(*name)
                                            .size(LabelSize::Small)
                                            .weight(FontWeight(*weight as f32)),
                                    )
                                    .child(
                                        Label::new(weight.to_string())
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                    )
                                    .into_any_element()
                            },
                            move |window, cx| {
                                designer
                                    .update(cx, |this, cx| {
                                        this.set_property(&target, &weight.to_string(), window, cx)
                                    })
                                    .log_err();
                            },
                        );
                    }
                    menu
                }))
            }))
            .trigger(
                IconButton::new(("erb-font-weight-button", index), IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted),
            )
            .anchor(Anchor::TopRight)
            .into_any_element()
    }

    /// The Data group's last row, where a `data-*` attribute of any name is
    /// added.
    fn data_addition_row(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name_editor = self.data_name.read(cx).editor().clone();
        let value_editor = self.data_value.read(cx).editor().clone();
        let name_cell = div()
            .w_full()
            .text_sm()
            .child(name_editor.render(window, cx))
            .into_any_element();
        let value_cell = value_editor.render(window, cx);
        let add = IconButton::new("erb-add-data", IconName::Plus)
            .icon_size(IconSize::XSmall)
            .icon_color(Color::Muted)
            .tooltip(Tooltip::text("Add Data Attribute"))
            .on_click(cx.listener(|this, _, window, cx| this.commit_data_addition(window, cx)))
            .into_any_element();
        self.grid_row(name_cell, value_cell, vec![add], false, cx)
            .into_any_element()
    }

    /// The notes under the class row: what each of the classes sets.
    fn class_notes(
        &self,
        property: &Property,
        classes: &[(String, Vec<css::Rule>)],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut notes = Vec::new();
        for class in property.value.split_whitespace() {
            let Some((_, rules)) = classes.iter().find(|(name, _)| name == class) else {
                continue;
            };
            for rule in rules {
                notes.push(
                    h_flex()
                        .gap_1()
                        .child(
                            Label::new(rule.written.clone())
                                .size(LabelSize::XSmall)
                                .color(Color::Accent)
                                .buffer_font(cx),
                        )
                        .child(
                            Label::new(rule_summary(rule))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .buffer_font(cx)
                                .truncate(),
                        )
                        .into_any_element(),
                );
            }
        }
        notes
    }

    /// Keeps the rows that list the property `target` open, so a value set
    /// or cleared there doesn't close them under the user.
    fn keep_group_open(&mut self, target: &PropertyTarget) {
        let Some(property) = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.property(target))
        else {
            return;
        };
        let group = property.group;
        let aria = property.label.starts_with("aria-");
        self.group_choices.insert(group, true);
        if matches!(target, PropertyTarget::Style(_)) {
            self.group_choices.insert("style", true);
        }
        if aria {
            self.group_choices.insert("aria", true);
        }
    }

    /// A row that opens and closes the rows under it, such as `data` over
    /// the data attributes, with how many of them are set.
    fn compound_row(
        &self,
        key: &'static str,
        label: &'static str,
        summary: String,
        open: bool,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let label = Label::new(label)
            .size(LabelSize::Small)
            .color(if summary.is_empty() {
                Color::Muted
            } else {
                Color::Default
            })
            .truncate()
            .into_any_element();
        h_flex()
            .id(SharedString::from(format!("erb-compound-{key}")))
            .w_full()
            .min_h(px(26.))
            .cursor_pointer()
            .hover(|row| row.bg(colors.ghost_element_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.group_choices.insert(key, !open);
                cx.notify();
            }))
            .child(self.label_cell(
                SharedString::from(format!("erb-compound-label-{key}")).into(),
                label,
                false,
                None,
                RowNesting {
                    depth,
                    expander: Some((key, open)),
                },
                cx,
            ))
            .child(
                div().flex_1().min_w_0().pl_2().pr_1().child(
                    Label::new(summary)
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                ),
            )
            .into_any_element()
    }

    fn render_inspector_content(
        &self,
        inspector: &Inspector,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let colors = cx.theme().colors().clone();
        let classes = self.page_styles.classes();
        let applied = self.applied_styles(node);
        let filter = self.property_filter.read(cx).text(cx);
        let filtering = !filter.trim().is_empty();
        // One list, as Delphi's Object Inspector has: the properties as
        // plain rows, and the ones made of many, the data and aria
        // attributes and the style, as rows that open to list them.
        let mut plain = Vec::new();
        let mut data = Vec::new();
        let mut aria = Vec::new();
        let mut style_attribute = None;
        let mut css = Vec::<(&'static str, Vec<usize>)>::new();
        for (index, property) in inspector.properties.iter().enumerate() {
            if !matches_filter(property, &filter) {
                continue;
            }
            if matches!(property.target, PropertyTarget::Style(_)) {
                match css.iter_mut().find(|(group, _)| *group == property.group) {
                    Some((_, indices)) => indices.push(index),
                    None => css.push((property.group, vec![index])),
                }
            } else if is_style_attribute(property) {
                style_attribute = Some(index);
            } else if property.group == DATA_GROUP {
                data.push(index);
            } else if property.label.starts_with("aria-") {
                aria.push(index);
            } else {
                plain.push(index);
            }
        }
        // Each list is in alphabetical order, as Delphi's Object Inspector
        // arranges properties by name.
        let label_of = |index: &usize| {
            inspector
                .properties
                .get(*index)
                .map(|property| property.label.to_lowercase())
                .unwrap_or_default()
        };
        plain.sort_by_cached_key(label_of);
        data.sort_by_cached_key(label_of);
        aria.sort_by_cached_key(label_of);
        for (_, indices) in &mut css {
            indices.sort_by_cached_key(label_of);
        }
        let count = |indices: &[usize]| {
            let set = indices
                .iter()
                .filter(|index| {
                    inspector
                        .properties
                        .get(**index)
                        .is_some_and(|property| !property.value.is_empty())
                })
                .count();
            if set > 0 {
                format!("{set} set")
            } else {
                String::new()
            }
        };
        let expanded =
            |key: &'static str| filtering || self.group_choices.get(key).copied().unwrap_or(false);
        let mut specs = plain
            .iter()
            .map(|index| InspectorRow::Property(*index, RowNesting::default()))
            .collect::<Vec<_>>();
        if !data.is_empty() || !filtering {
            let open = expanded(DATA_GROUP);
            specs.push(InspectorRow::Compound {
                key: DATA_GROUP,
                label: "data",
                summary: count(&data),
                open,
                depth: 0,
            });
            if open {
                specs.extend(
                    data.iter()
                        .map(|index| InspectorRow::Property(*index, RowNesting::child(1))),
                );
                if !filtering {
                    specs.push(InspectorRow::DataAddition);
                }
            }
        }
        if !aria.is_empty() {
            let open = expanded("aria");
            specs.push(InspectorRow::Compound {
                key: "aria",
                label: "aria",
                summary: count(&aria),
                open,
                depth: 0,
            });
            if open {
                specs.extend(
                    aria.iter()
                        .map(|index| InspectorRow::Property(*index, RowNesting::child(1))),
                );
            }
        }
        if style_attribute.is_some() || !css.is_empty() {
            let css_indices = css
                .iter()
                .flat_map(|(_, indices)| indices.iter().copied())
                .collect::<Vec<_>>();
            let open = expanded("style");
            specs.push(match style_attribute {
                Some(index) => InspectorRow::Property(
                    index,
                    RowNesting {
                        depth: 0,
                        expander: Some(("style", open)),
                    },
                ),
                None => InspectorRow::Compound {
                    key: "style",
                    label: "style",
                    summary: count(&css_indices),
                    open,
                    depth: 0,
                },
            });
            if open {
                for (group, indices) in &css {
                    let group_open = expanded(group);
                    specs.push(InspectorRow::Compound {
                        key: group,
                        label: group,
                        summary: count(indices),
                        open: group_open,
                        depth: 1,
                    });
                    if group_open {
                        specs.extend(
                            indices
                                .iter()
                                .map(|index| InspectorRow::Property(*index, RowNesting::child(2))),
                        );
                    }
                }
            }
        }
        let mut rows = Vec::new();
        let mut notes = Vec::new();
        for spec in specs {
            match spec {
                InspectorRow::Property(index, nesting) => {
                    let Some(property) = inspector.properties.get(index) else {
                        continue;
                    };
                    if is_class_field(property) {
                        notes = self.class_notes(property, &classes, cx);
                    }
                    rows.push(
                        self.property_row(index, property, &classes, &applied, nesting, window, cx),
                    );
                }
                InspectorRow::Compound {
                    key,
                    label,
                    summary,
                    open,
                    depth,
                } => rows.push(self.compound_row(key, label, summary, open, depth, cx)),
                InspectorRow::DataAddition => rows.push(self.data_addition_row(window, cx)),
            }
        }
        let mut sections = Vec::new();
        if !rows.is_empty() {
            sections.push(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(self.grid(rows, cx))
                    .children(notes.into_iter().map(|note| div().pl_1().child(note))),
            );
        }
        let nothing_found = filtering && sections.is_empty();
        let filter_field = (inspector.properties.len() > 6)
            .then(|| div().w_full().child(self.property_filter.clone()));
        let comment = match &node.kind {
            NodeKind::Comment(text) => Some(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(colors.element_background)
                    .child(
                        Label::new(text.trim().to_string())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .buffer_font(cx),
                    ),
            ),
            _ => None,
        };
        // One line naming the selection and its kind, as the object selector
        // at the top of Delphi's Object Inspector does.
        let header = h_flex()
            .w_full()
            .gap_1p5()
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(colors.element_background)
            .child(
                Icon::new(node_icon(node))
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(inspector.title.clone())
                        .size(LabelSize::Small)
                        .buffer_font(cx)
                        .truncate(),
                ),
            )
            .child(
                Label::new(inspector.subtitle)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            );
        let pinned = v_flex()
            .w_full()
            .gap_1p5()
            .child(header)
            .children(filter_field)
            .into_any_element();
        let body = v_flex()
            .w_full()
            .gap_2()
            .children(comment)
            .when(nothing_found, |content| {
                content.child(
                    Label::new("No property has that name.")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
            })
            .children(sections)
            .into_any_element();
        (pinned, body)
    }

    /// The strip on a side panel's inner edge that drags to resize it, and
    /// puts it back to its first width on a double click.
    fn resize_handle(&self, panel: SidePanel, cx: &mut Context<Self>) -> AnyElement {
        let handle = div()
            .id(match panel {
                SidePanel::Palette => "erb-palette-resize",
                SidePanel::Inspector => "erb-inspector-resize",
            })
            .absolute()
            .top_0()
            .h_full()
            .w(RESIZE_HANDLE_WIDTH)
            .cursor_col_resize()
            .on_drag(DraggedPanelEdge(panel), |edge, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| DraggedPanelEdge(edge.0))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    match panel {
                        SidePanel::Palette => this.palette_width = PALETTE_WIDTH,
                        SidePanel::Inspector => this.inspector_width = INSPECTOR_WIDTH,
                    }
                    cx.notify();
                }
            }))
            .occlude();
        // Half of the strip lies over the canvas, so the edge is easy to grab.
        match panel {
            SidePanel::Palette => handle.left(-RESIZE_HANDLE_WIDTH / 2.),
            SidePanel::Inspector => handle.right(-RESIZE_HANDLE_WIDTH / 2.),
        }
        .into_any_element()
    }

    /// Resizes `panel` so its inner edge is at `x`, within `bounds`, the
    /// designer's.
    fn resize_panel(
        &mut self,
        panel: SidePanel,
        x: Pixels,
        bounds: gpui::Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let other = match panel {
            SidePanel::Palette => self.inspector_width,
            SidePanel::Inspector => self.palette_width,
        };
        let widest = (bounds.size.width - other - MIN_CANVAS_WIDTH).max(MIN_PANEL_WIDTH);
        match panel {
            SidePanel::Palette => {
                self.palette_width = (bounds.right() - x).clamp(MIN_PANEL_WIDTH, widest);
            }
            SidePanel::Inspector => {
                self.inspector_width = (x - bounds.left()).clamp(MIN_PANEL_WIDTH, widest);
            }
        }
        cx.notify();
    }

    fn render_inspector(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The header and the filter stay put while the properties scroll.
        let (pinned, content) = match (&self.inspector, self.selected_node()) {
            (Some(inspector), Some(node)) => {
                let (pinned, body) = self.render_inspector_content(inspector, node, window, cx);
                (Some(pinned), body)
            }
            _ => (
                None,
                v_flex()
                    .w_full()
                    .pt_4()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(IconName::ListTree)
                            .size(IconSize::Medium)
                            .color(Color::Muted),
                    )
                    .child(
                        Label::new("Select an element on the canvas to see its properties.")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element(),
            ),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .children(pinned.map(|pinned| div().flex_none().px_2().pb_2().child(pinned)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("erb-inspector")
                            .size_full()
                            .px_2()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .child(content),
                    )
                    .vertical_scrollbar_for(&self.inspector_scroll, window, cx),
            )
            .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for ErbDesigner {}

impl Focusable for ErbDesigner {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for ErbDesigner {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "View".to_string())
            .into()
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn breadcrumb_location(&self, _cx: &App) -> ToolbarItemLocation {
        ToolbarItemLocation::PrimaryLeft
    }

    fn breadcrumbs(&self, cx: &App) -> Option<(Vec<HighlightedText>, Option<Font>)> {
        visual_editor::file_breadcrumbs(&self.buffer, &self.project, cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn has_conflict(&self, cx: &App) -> bool {
        self.buffer.read(cx).has_conflict()
    }

    fn can_save(&self, _cx: &App) -> bool {
        true
    }

    fn save(
        &mut self,
        _options: SaveOptions,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.commit_inspector(window, cx);
        let buffer = self.buffer.clone();
        project.update(cx, |project, cx| project.save_buffer(buffer, cx))
    }
}

impl Render for ErbDesigner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_page(window);
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsErbDesigner");
        // Keys such as Backspace act on the selected element only while
        // nothing is being typed in.
        if !self.typing(window, cx) {
            key_context.add("not_editing");
        }
        h_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            // A popup occludes the designer, so this runs only for a press
            // outside it. That press closes it and goes no further, as a
            // menu's does on macOS, rather than also clicking what's under it.
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                if this.dismiss_popups(cx) {
                    cx.stop_propagation();
                }
            }))
            .bg(colors.editor_background)
            .on_action(
                cx.listener(|this, _: &DeleteElement, window, cx| this.delete_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DuplicateElement, window, cx| {
                this.duplicate_selected(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectParent, window, cx| this.select_parent(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowElementInCode, window, cx| {
                    this.show_in_code(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.select_adjacent(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.select_adjacent(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectFirstChild, window, cx| {
                this.select_first_child(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CollapseOrSelectParent, window, cx| {
                this.collapse_or_select_parent(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveElementUp, window, cx| {
                this.move_selected(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveElementDown, window, cx| {
                this.move_selected(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyElement, _, cx| {
                this.copy_selected(cx);
            }))
            .on_action(
                cx.listener(|this, _: &CutElement, window, cx| this.cut_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PasteElement, window, cx| this.paste(window, cx)))
            .on_action(cx.listener(|this, _: &editor::actions::Tab, window, cx| {
                this.next_placeholder(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &editor::actions::Backtab, window, cx| {
                    this.next_placeholder(false, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| this.cancel(window, cx)))
            .on_action(
                cx.listener(|this, _: &editor::actions::Cancel, window, cx| {
                    this.cancel(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, window, cx| {
                this.commit_inspector(window, cx);
                this.buffer.update(cx, |buffer, cx| {
                    buffer.undo(cx);
                });
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| {
                    buffer.redo(cx);
                });
            }))
            .on_action(
                cx.listener(|this, _: &zed_actions::search::FocusSearch, window, cx| {
                    let editor = this.search.read(cx).editor().clone();
                    window.focus(&editor.focus_handle(cx), cx);
                    editor.select_all(window, cx);
                }),
            )
            // The outermost element hears a drag move first: it starts the
            // search for the node under the pointer, which the nodes carry on.
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<DesignerDrag>, _, cx| {
                    this.start_drag_move(cx)
                }),
            )
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<DraggedText>, _, cx| this.start_drag_move(cx)),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedPanelEdge>, _, cx| {
                    let panel = event.drag(cx).0;
                    this.resize_panel(panel, event.event.position.x, event.bounds, cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedLabelEdge>, _, cx| {
                    this.resize_label_column(event.event.position.x, event.bounds, cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedNumber>, window, cx| {
                    this.scrub_to(event.event.position.x, window, cx);
                }),
            )
            .when(self.inspector_open, |designer| {
                designer.child(self.render_left_panel(window, cx))
            })
            .child(self.render_canvas(window, cx))
            .when(self.palette_open, |designer| {
                designer.child(self.render_palette_panel(window, cx))
            })
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    anchored()
                        .position(*position)
                        .anchor(Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(1)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handles_views() {
        assert!(is_view_path("app/views/posts/index.html.erb"));
        assert!(!is_view_path("config/database.yml.erb"));
        assert!(!is_view_path("app/views/posts/index.json.jbuilder"));
    }

    pub(super) fn apply(text: &str, edit: &ViewEdit) -> String {
        let mut result = text.to_string();
        let mut edits = edit.edits.clone();
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, new_text) in edits {
            result.replace_range(range, &new_text);
        }
        result
    }

    fn apply_one(text: &str, edit: Option<(Range<usize>, String)>) -> String {
        let (range, new_text) = edit.expect("an edit");
        let mut result = text.to_string();
        result.replace_range(range, &new_text);
        result
    }

    pub(super) fn find<'a>(
        nodes: &'a [Node],
        predicate: &dyn Fn(&Node) -> bool,
    ) -> Option<&'a Node> {
        for node in nodes {
            if predicate(node) {
                return Some(node);
            }
            if let Some(found) = find(&node.children, predicate) {
                return Some(found);
            }
        }
        None
    }

    fn element<'a>(nodes: &'a [Node], tag: &str) -> &'a Node {
        find(nodes, &|node| node.tag().as_deref() == Some(tag)).expect("the element")
    }

    const FORM: &str = r#"<%= form_with(model: customer) do |form| %>
  <% if customer.errors.any? %>
    <div style="color: red">
      <h2><%= pluralize(customer.errors.count, "error") %> prohibited this customer from being saved:</h2>
    </div>
  <% end %>

  <div>
    <%= form.label :name, style: "display: block" %>
    <%= form.text_field :name %>
  </div>

  <div>
    <%= form.submit %>
  </div>
<% end %>
"#;

    #[test]
    fn test_parses_elements_text_and_erb() {
        let text = "<p class=\"lead\" hidden>Hello <b>wörld</b></p>\n<img src=\"a.png\">\n";
        let nodes = parse_view(text).unwrap();
        assert_eq!(nodes.len(), 2);
        let paragraph = &nodes[0];
        assert_eq!(paragraph.tag().as_deref(), Some("p"));
        assert_eq!(
            &text[paragraph.range.clone()],
            "<p class=\"lead\" hidden>Hello <b>wörld</b></p>"
        );
        let class = paragraph.attribute("class").unwrap();
        assert_eq!(class.value.as_deref(), Some("lead"));
        assert_eq!(&text[class.range.clone()], "class=\"lead\"");
        assert_eq!(paragraph.attribute("hidden").unwrap().value, None);
        assert_eq!(paragraph.children[0].kind, NodeKind::Text("Hello".into()));
        let bold = &paragraph.children[1];
        // Herb counts columns in characters, which the offsets convert.
        assert_eq!(&text[bold.range.clone()], "<b>wörld</b>");
        assert_eq!(&text[bold.inner.clone().unwrap()], "wörld");
        let image = &nodes[1];
        assert_eq!(image.inner, None);
        assert_eq!(&text[image.range.clone()], "<img src=\"a.png\">");
    }

    #[test]
    fn test_parses_erb_blocks_and_branches() {
        let nodes = parse_view(FORM).unwrap();
        let [form] = nodes.as_slice() else {
            panic!("one node: {nodes:?}");
        };
        let NodeKind::Block { ruby, output } = &form.kind else {
            panic!("a block: {form:?}");
        };
        assert!(output);
        assert_eq!(ruby.code, "form_with(model: customer) do |form|");
        assert_eq!(&FORM[ruby.range.clone()], ruby.code);
        let call = form.helper().unwrap();
        assert_eq!(call.name, "form_with");
        assert_eq!(call.block_variable.as_deref(), Some("form"));
        assert_eq!(call.keyword("model").unwrap().value, "customer");
        assert!(FORM[form.inner.clone().unwrap()].ends_with("</div>\n"));

        let text = "<% if a %>\n  <p>A</p>\n<% elsif b %>\n  <p>B</p>\n<% else %>\n  <p>C</p>\n<% end %>\n";
        let nodes = parse_view(text).unwrap();
        let block = &nodes[0];
        assert_eq!(block.children.len(), 3);
        assert_eq!(
            block.children[1].kind,
            NodeKind::Branch(Ruby {
                code: "elsif b".into(),
                range: 25..32,
            })
        );
        assert_eq!(
            &text[block.children[1].range.clone()],
            "<% elsif b %>\n  <p>B</p>\n"
        );
        assert_eq!(block.children[2].children[0].tag().as_deref(), Some("p"));
        assert_eq!(&text[block.inner.clone().unwrap()], "\n  <p>A</p>\n");
    }

    #[test]
    fn test_unclosed_tags_are_errors() {
        let error = parse_view("<div>\n  <span>x</span>\n").unwrap_err();
        assert!(error.contains("<div>"), "{error}");
    }

    #[test]
    fn test_reads_the_scaffold_layout() {
        let text = r#"<!DOCTYPE html>
<html>
  <head>
    <title><%= content_for(:title) || "App" %></title>
    <meta name="viewport" content="width=device-width,initial-scale=1">
    <%= csrf_meta_tags %>
    <%# Includes all stylesheet files %>
    <%= stylesheet_link_tag :app, "data-turbo-track": "reload" %>
  </head>
  <body>
    <%= yield %>
  </body>
</html>
"#;
        let nodes = parse_view(text).unwrap();
        assert!(matches!(nodes[0].kind, NodeKind::Comment(_)));
        let body = element(&nodes, "body");
        assert!(matches!(&body.children[0].kind, NodeKind::Output(ruby) if ruby.code == "yield"));
        let stylesheet = find(&nodes, &|node| {
            node.helper()
                .is_some_and(|call| call.name == "stylesheet_link_tag")
        })
        .unwrap()
        .helper()
        .unwrap();
        assert_eq!(stylesheet.arguments.len(), 2);
        assert_eq!(
            stylesheet.arguments[1].key.as_deref(),
            Some("data-turbo-track")
        );
        assert_eq!(stylesheet.arguments[1].value, "\"reload\"");
    }

    #[test]
    fn test_helper_calls() {
        let text = "<%= link_to \"Show\", customer, class: \"button\" %>";
        let nodes = parse_view(text).unwrap();
        let call = nodes[0].helper().unwrap();
        assert_eq!(call.name, "link_to");
        assert_eq!(call.receiver, None);
        assert_eq!(call.string(0).as_deref(), Some("Show"));
        assert_eq!(call.positional_code(1), Some("customer"));
        let class = call.keyword("class").unwrap();
        assert_eq!(&text[class.range.clone()], "class: \"button\"");
        assert_eq!(&text[class.value_range.clone()], "\"button\"");
        assert_eq!(call.spec().unwrap().arguments, &["Text", "Path"]);

        let text = "<%= form.label :name, style: \"display: block\" %>";
        let call = parse_view(text).unwrap()[0].helper().unwrap();
        assert_eq!(call.receiver.as_deref(), Some("form"));
        assert_eq!(call.spec().unwrap().look, Look::Label);

        let text = "<title><%= content_for(:title) || \"App\" %></title>";
        let nodes = parse_view(text).unwrap();
        assert_eq!(nodes[0].children[0].helper(), None);
    }

    #[test]
    fn test_insert_before_after_and_inside() {
        let text = "<div>\n  <p>One</p>\n</div>\n";
        let nodes = parse_view(text).unwrap();
        let paragraph = element(&nodes, "p");
        let edit = insert(text, Some(paragraph), Placement::Before, "<h1>Title</h1>").unwrap();
        let result = apply(text, &edit);
        assert_eq!(result, "<div>\n  <h1>Title</h1>\n  <p>One</p>\n</div>\n");
        assert!(result[edit.select.unwrap()..].starts_with("<h1>"));

        let edit = insert(
            text,
            Some(paragraph),
            Placement::After,
            "<ul>\n  <li>Item</li>\n</ul>",
        )
        .unwrap();
        let result = apply(text, &edit);
        assert_eq!(
            result,
            "<div>\n  <p>One</p>\n  <ul>\n    <li>Item</li>\n  </ul>\n</div>\n"
        );
        assert!(result[edit.select.unwrap()..].starts_with("<ul>"));

        let div = element(&nodes, "div");
        let edit = insert(text, Some(div), Placement::Inside, "<p>Two</p>").unwrap();
        let result = apply(text, &edit);
        assert_eq!(result, "<div>\n  <p>One</p>\n  <p>Two</p>\n</div>\n");
        assert!(result[edit.select.unwrap()..].starts_with("<p>Two"));

        let text = "<section>\n  <div></div>\n</section>\n";
        let nodes = parse_view(text).unwrap();
        let edit = insert(
            text,
            Some(element(&nodes, "div")),
            Placement::Inside,
            "<p>x</p>",
        )
        .unwrap();
        assert_eq!(
            apply(text, &edit),
            "<section>\n  <div>\n    <p>x</p>\n  </div>\n</section>\n"
        );

        let edit = insert("<p>a</p>", None, Placement::Inside, "<p>b</p>").unwrap();
        assert_eq!(apply("<p>a</p>", &edit), "<p>a</p>\n<p>b</p>\n");
    }

    #[test]
    fn test_every_component_parses() {
        let contexts = [
            InsertContext::default(),
            InsertContext {
                form: Some("form".into()),
                model: Some("@post".into()),
            },
        ];
        for component in COMPONENTS {
            assert!(
                Section::ALL.contains(&component.section),
                "{} is in no listed section",
                component.name
            );
            for context in &contexts {
                let snippet = (component.snippet)(context);
                let nodes = parse_view(&snippet)
                    .unwrap_or_else(|error| panic!("{}: {error}", component.name));
                assert!(!nodes.is_empty(), "{} writes nothing", component.name);
            }
        }
    }

    #[test]
    fn test_insert_into_an_erb_block() {
        let text = "<%= form_with url: root_path do |form| %>\n<% end %>\n";
        let nodes = parse_view(text).unwrap();
        let ancestors = ancestry(&nodes, nodes[0].range.start);
        let context = insert_context(&ancestors, None);
        assert_eq!(context.form.as_deref(), Some("form"));
        let text_field = COMPONENTS
            .iter()
            .find(|component| component.name == "text_field")
            .unwrap();
        let snippet = (text_field.snippet)(&context);
        assert_eq!(snippet, "<%= form.text_field :name %>");
        let edit = insert(text, Some(&nodes[0]), Placement::Inside, &snippet).unwrap();
        assert_eq!(
            apply(text, &edit),
            "<%= form_with url: root_path do |form| %>\n  <%= form.text_field :name %>\n<% end %>\n"
        );
        assert_eq!(
            (text_field.snippet)(&insert_context(&[], None)),
            "<%= text_field_tag :name %>"
        );
        assert_eq!(
            insert_context(&[], Some("app/views/posts/_form.html.erb"))
                .model
                .as_deref(),
            Some("@post")
        );
    }

    #[test]
    fn test_structure_tools() {
        let text = "<ul>\n  <li>A</li>\n  <li>B</li>\n</ul>\n<table>\n  <tbody>\n    <tr>\n      <th>X</th>\n      <td>Y</td>\n    </tr>\n  </tbody>\n</table>\n<p>C</p>\n";
        let nodes = parse_view(text).unwrap();
        let list = element(&nodes, "ul");
        let (start, placement, snippet) = new_item(list).unwrap();
        let edit = insert(text, node_at(&nodes, start), placement, &snippet).unwrap();
        assert!(
            apply(text, &edit).starts_with("<ul>\n  <li>A</li>\n  <li>B</li>\n  <li></li>\n</ul>")
        );

        let table = element(&nodes, "table");
        let (start, placement, snippet) = new_item(table).unwrap();
        assert_eq!(start, element(&nodes, "tbody").range.start);
        assert_eq!(placement, Placement::Inside);
        assert_eq!(snippet, "<tr>\n  <th></th>\n  <td></td>\n</tr>");
        assert!(new_item(element(&nodes, "p")).is_none());

        let first = element(&nodes, "li");
        let (previous, next) = neighbors(&nodes, first.range.start);
        assert!(previous.is_none());
        assert!(next.is_some_and(|next| node_source(text, next) == "<li>B</li>"));
        let (previous, next) = neighbors(&nodes, element(&nodes, "table").range.start);
        assert_eq!(previous.and_then(|node| node.tag()).as_deref(), Some("ul"));
        assert_eq!(next.and_then(|node| node.tag()).as_deref(), Some("p"));
    }

    #[test]
    fn test_move_delete_and_duplicate() {
        let text = "<div>\n  <h1>A</h1>\n  <p>B</p>\n</div>\n<footer></footer>\n";
        let nodes = parse_view(text).unwrap();
        let heading = element(&nodes, "h1");
        let paragraph = element(&nodes, "p");
        let edit = move_node(text, heading, Some(paragraph), Placement::After).unwrap();
        let result = apply(text, &edit);
        assert_eq!(
            result,
            "<div>\n  <p>B</p>\n  <h1>A</h1>\n</div>\n<footer></footer>\n"
        );
        assert!(result[edit.select.unwrap()..].starts_with("<h1>A"));

        let edit = move_node(text, paragraph, Some(heading), Placement::Before).unwrap();
        let result = apply(text, &edit);
        assert_eq!(
            result,
            "<div>\n  <p>B</p>\n  <h1>A</h1>\n</div>\n<footer></footer>\n"
        );
        assert!(result[edit.select.unwrap()..].starts_with("<p>B"));

        let footer = element(&nodes, "footer");
        let edit = move_node(text, heading, Some(footer), Placement::Inside).unwrap();
        let result = apply(text, &edit);
        assert_eq!(
            result,
            "<div>\n  <p>B</p>\n</div>\n<footer>\n  <h1>A</h1>\n</footer>\n"
        );
        assert!(result[edit.select.unwrap()..].starts_with("<h1>A"));

        let div = element(&nodes, "div");
        assert_eq!(
            move_node(text, div, Some(paragraph), Placement::After),
            None
        );

        assert_eq!(
            apply(text, &delete(text, paragraph)),
            "<div>\n  <h1>A</h1>\n</div>\n<footer></footer>\n"
        );
        assert_eq!(
            apply(text, &duplicate(text, paragraph).unwrap()),
            "<div>\n  <h1>A</h1>\n  <p>B</p>\n  <p>B</p>\n</div>\n<footer></footer>\n"
        );
    }

    #[test]
    fn test_set_attribute_and_text() {
        let text = "<div class=\"a\" id=\"x\">Hi</div>";
        let nodes = parse_view(text).unwrap();
        let div = &nodes[0];
        assert_eq!(
            apply_one(text, set_attribute(text, div, "class", "b c")),
            "<div class=\"b c\" id=\"x\">Hi</div>"
        );
        assert_eq!(
            apply_one(text, set_attribute(text, div, "id", "")),
            "<div class=\"a\">Hi</div>"
        );
        assert_eq!(
            apply_one(text, set_attribute(text, div, "title", "Say \"hi\"")),
            "<div class=\"a\" id=\"x\" title=\"Say &quot;hi&quot;\">Hi</div>"
        );
        assert_eq!(set_attribute(text, div, "title", ""), None);
        assert_eq!(
            apply_one(text, set_text(text, div, "Hello")),
            "<div class=\"a\" id=\"x\">Hello</div>"
        );

        let text = "<input type=\"text\" />";
        let nodes = parse_view(text).unwrap();
        assert_eq!(
            apply_one(text, set_attribute(text, &nodes[0], "name", "q")),
            "<input type=\"text\" name=\"q\" />"
        );
    }

    #[test]
    fn test_set_argument() {
        let text = "<%= link_to \"Show\", customer %>";
        let call = parse_view(text).unwrap()[0].helper().unwrap();
        assert_eq!(
            apply_one(
                text,
                set_argument(
                    &call,
                    &ArgumentSlot::Positional(0),
                    &argument_code("View", true)
                )
            ),
            "<%= link_to \"View\", customer %>"
        );
        assert_eq!(
            apply_one(
                text,
                set_argument(&call, &ArgumentSlot::Keyword("class".into()), "\"btn\"")
            ),
            "<%= link_to \"Show\", customer, class: \"btn\" %>"
        );
        assert_eq!(
            apply_one(text, set_argument(&call, &ArgumentSlot::Positional(1), "")),
            "<%= link_to \"Show\" %>"
        );

        let text = "<%= f.submit class: \"btn\" %>";
        let call = parse_view(text).unwrap()[0].helper().unwrap();
        assert_eq!(
            apply_one(
                text,
                set_argument(&call, &ArgumentSlot::Positional(0), "\"Save\"")
            ),
            "<%= f.submit \"Save\", class: \"btn\" %>"
        );
        assert_eq!(
            apply_one(
                text,
                set_argument(&call, &ArgumentSlot::Keyword("class".into()), "")
            ),
            "<%= f.submit %>"
        );

        let text = "<%= image_tag(\"a.png\") %>";
        let call = parse_view(text).unwrap()[0].helper().unwrap();
        assert_eq!(
            apply_one(
                text,
                set_argument(&call, &ArgumentSlot::Keyword("alt".into()), "\"A\"")
            ),
            "<%= image_tag(\"a.png\", alt: \"A\") %>"
        );
        assert_eq!(argument_text("\"Show\""), ("Show".to_string(), true));
        assert_eq!(argument_text("customer"), ("customer".to_string(), false));
    }

    fn property<'a>(description: &'a Description, label: &str) -> Option<&'a Property> {
        description
            .properties
            .iter()
            .find(|property| property.label.as_ref() == label)
    }

    fn labels_in(description: &Description, group: &str) -> Vec<String> {
        description
            .properties
            .iter()
            .filter(|property| property.group == group)
            .map(|property| property.label.to_string())
            .collect()
    }

    #[test]
    fn test_styles_of_elements_and_helpers() {
        let text = r#"<p class="notice big" style="color: green; line-height: 2">Hi</p>"#;
        let nodes = parse_view(text).unwrap();
        let paragraph = element(&nodes, "p");
        let styled = styling(paragraph).unwrap();
        assert!(styled.editable);
        let (tag, attributes) = page_element(paragraph).unwrap();
        assert_eq!(tag, "p");
        assert!(attributes.contains(&("class".to_string(), "notice big".to_string())));

        // The style is shown property by property, each in its group.
        let description = describe(paragraph);
        let color = property(&description, "color").unwrap();
        assert_eq!((color.group, color.value.as_str()), ("Text", "green"));
        assert_eq!(
            property(&description, "line-height").map(|property| property.value.as_str()),
            Some("2")
        );
        assert!(property(&description, "style").is_none());
        assert_eq!(
            apply_one(
                text,
                set_style(
                    text,
                    paragraph,
                    &css::set_declaration(&styled.style, "color", "red")
                )
            ),
            r#"<p class="notice big" style="color: red; line-height: 2">Hi</p>"#
        );

        // A style with ERB in it stays one row.
        let text = r#"<div style="<%= style %>">x</div>"#;
        let nodes = parse_view(text).unwrap();
        let description = describe(element(&nodes, "div"));
        assert!(property(&description, "style").is_some());
        assert!(property(&description, "color").is_none());

        let text = r#"<%= link_to "Home", root_path, style: "color: red" %>"#;
        let nodes = parse_view(text).unwrap();
        let link = &nodes[0];
        assert_eq!(styling(link).unwrap().style, "color: red");
        let (tag, attributes) = page_element(link).unwrap();
        assert_eq!(tag, "a");
        assert!(attributes.contains(&("style".to_string(), "color: red".to_string())));
        let description = describe(link);
        assert!(
            description
                .properties
                .iter()
                .any(|property| is_class_field(property)),
            "a helper offers its class even without one"
        );
        assert_eq!(
            property(&description, "color").map(|property| property.value.as_str()),
            Some("red")
        );
        assert_eq!(
            apply_one(text, set_style(text, link, "color: blue")),
            r#"<%= link_to "Home", root_path, style: "color: blue" %>"#
        );
    }

    #[test]
    fn test_inspector_lists_every_property() {
        let text = "<%= form_with(model: customer) do |form| %>\n<% end %>";
        let nodes = parse_view(text).unwrap();
        let description = describe(&nodes[0]);
        let options = labels_in(&description, "Options");
        assert_eq!(options[..3], ["model", "scope", "url"], "{options:?}");
        assert_eq!(labels_in(&description, "Identity")[..2], ["id", "class"]);
        for option in ["model", "scope", "url", "method", "local", "html", "data"] {
            assert!(options.contains(&option.to_string()), "{option}");
        }
        assert_eq!(
            property(&description, "model").map(|property| property.value.as_str()),
            Some("customer")
        );
        assert_eq!(
            property(&description, "local").map(|property| property.kind),
            Some(Kind::Flag)
        );
        // The form tag's own attributes, but not those its options cover.
        let links = labels_in(&description, "Link and Source");
        assert!(links.contains(&"action".to_string()));
        assert!(!links.contains(&"method".to_string()));
        assert!(labels_in(&description, "Accessibility").contains(&"aria-label".to_string()));
        assert!(labels_in(&description, "Behavior").contains(&"hidden".to_string()));

        // A builder's select takes its HTML attributes in a hash of their own.
        let text = "<%= form.select :status, statuses %>";
        let nodes = parse_view(text).unwrap();
        let description = describe(&nodes[0]);
        assert!(property(&description, "class").is_none());
        assert!(property(&description, "include_blank").is_some());

        let text = r#"<a href="/" data-turbo="false" data-x="1">Home</a>"#;
        let nodes = parse_view(text).unwrap();
        let description = describe(element(&nodes, "a"));
        assert_eq!(labels_in(&description, "Content"), ["Text"]);
        assert_eq!(
            labels_in(&description, "Link and Source"),
            [
                "href",
                "target",
                "rel",
                "download",
                "hreflang",
                "referrerpolicy",
                "ping"
            ]
        );
        // Every `data-*` attribute is in one group, the element's own last.
        let data = labels_in(&description, DATA_GROUP);
        assert_eq!(data.first().map(String::as_str), Some("data-controller"));
        assert_eq!(data.last().map(String::as_str), Some("data-x"));
        let turbo = property(&description, "data-turbo").unwrap();
        assert_eq!((turbo.group, turbo.value.as_str()), (DATA_GROUP, "false"));
        assert!(property(&description, "aria-label").is_some());
        assert!(matches_filter(turbo, "TURBO"));
        assert!(!matches_filter(turbo, "aria"));

        assert_eq!(
            block_caption("form_with(model: customer) do |form|"),
            "form_with(model: customer)"
        );
        assert_eq!(
            block_caption("if customer.errors.any?"),
            "if customer.errors.any?"
        );
        assert_eq!(
            block_caption("turbo_frame_tag :list do"),
            "turbo_frame_tag :list"
        );
    }

    #[test]
    fn test_flags() {
        let text = r#"<input type="text" required>"#;
        let nodes = parse_view(text).unwrap();
        let input = element(&nodes, "input");
        let description = describe(input);
        let required = property(&description, "required").unwrap();
        assert_eq!(required.value, "true");
        assert!(required.is_flag());
        let disabled = property(&description, "disabled").unwrap();
        assert!(disabled.is_flag() && disabled.value.is_empty());
        assert_eq!(
            apply_one(text, set_flag_attribute(text, input, "required", false)),
            r#"<input type="text">"#
        );
        assert_eq!(
            apply_one(text, set_flag_attribute(text, input, "disabled", true)),
            r#"<input type="text" required disabled>"#
        );

        // An option that's Ruby deciding isn't a check box.
        let text = "<%= form.text_field :name, disabled: locked? %>";
        let nodes = parse_view(text).unwrap();
        let description = describe(&nodes[0]);
        assert!(!property(&description, "disabled").unwrap().is_flag());
        assert!(property(&description, "required").unwrap().is_flag());

        // Attributes with dashes are written as quoted keys.
        let call = nodes[0].helper().unwrap();
        assert_eq!(
            apply_one(
                text,
                set_argument(
                    &call,
                    &ArgumentSlot::Keyword("data-turbo-confirm".into()),
                    "\"Sure?\""
                )
            ),
            "<%= form.text_field :name, disabled: locked?, \"data-turbo-confirm\": \"Sure?\" %>"
        );
    }

    #[test]
    fn test_group_order() {
        let groups_of = |view: &str| {
            let nodes = parse_view(view).unwrap();
            let mut groups = Vec::<&str>::new();
            for property in describe(&nodes[0]).properties {
                if !groups.contains(&property.group) {
                    groups.push(property.group);
                }
            }
            // The Style tab's groups come together, in their own order, and
            // stand here as one.
            let style_groups = groups
                .iter()
                .copied()
                .filter(|group| STYLE_GROUPS.contains(group))
                .collect::<Vec<_>>();
            assert_eq!(style_groups, STYLE_GROUPS[..STYLE_GROUPS.len() - 1]);
            let mut summary = Vec::new();
            for group in groups {
                let group = if STYLE_GROUPS.contains(&group) {
                    "Style"
                } else {
                    group
                };
                if summary.last() != Some(&group) {
                    summary.push(group);
                }
            }
            summary
        };
        assert_eq!(
            groups_of("<a href=\"/\" data-x=\"1\">Home</a>"),
            [
                "Content",
                "Identity",
                "Link and Source",
                "Form",
                "Behavior",
                DATA_GROUP,
                "Accessibility",
                "Style"
            ]
        );
        assert_eq!(
            groups_of("<%= link_to \"Home\", root_path %>"),
            [
                "Arguments",
                "Options",
                "Identity",
                "Link and Source",
                "Behavior",
                DATA_GROUP,
                "Accessibility",
                "Style"
            ]
        );
    }

    #[test]
    fn test_stimulus_properties() {
        let facts = ProjectFacts::with_stimulus_controllers(vec![StimulusController {
            identifier: "search".to_string(),
            targets: vec!["input".to_string()],
            values: vec![
                ("refreshInterval".to_string(), "Number".to_string()),
                ("open".to_string(), "Boolean".to_string()),
            ],
            classes: vec!["active".to_string()],
            outlets: vec!["result-list".to_string()],
            actions: vec!["submit".to_string()],
            params: vec!["itemId".to_string()],
        }]);
        let text = r#"<div data-controller="search" data-search-open-value="true"><input type="text"></div>"#;
        let nodes = parse_view(text).unwrap();
        let labels = |start: usize| {
            let path = ancestry(&nodes, start);
            let node = path.last().unwrap();
            let mut description = describe(node);
            add_stimulus_properties(&mut description, &path, &facts);
            description
        };

        let outer = labels(0);
        let data = labels_in(&outer, DATA_GROUP);
        let after_action = data
            .iter()
            .skip_while(|label| label.as_str() != "data-action")
            .skip(1)
            .take(5)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            after_action,
            [
                "data-search-target",
                "data-search-refresh-interval-value",
                "data-search-open-value",
                "data-search-active-class",
                "data-search-result-list-outlet",
            ]
        );
        let open = property(&outer, "data-search-open-value").unwrap();
        assert_eq!(
            (open.value.as_str(), open.kind),
            ("true", Kind::Choice(BOOLEAN_VALUES))
        );
        assert_eq!(
            outer
                .properties
                .iter()
                .filter(|property| property.label.as_ref() == "data-search-open-value")
                .count(),
            1,
            "a set one isn't listed twice"
        );

        // Inside the controller's element, only its target is offered.
        let input = element(&nodes, "input");
        let inner = labels(input.range.start);
        let data = labels_in(&inner, DATA_GROUP);
        assert!(data.contains(&"data-search-target".to_string()));
        assert!(!data.contains(&"data-search-open-value".to_string()));

        // An action passes the params its controller reads; a controller
        // the app doesn't have still takes targets.
        let text = r#"<div data-controller="search clipboard"><button data-action="click->search#submit:prevent">Go</button></div>"#;
        let nodes = parse_view(text).unwrap();
        let button = element(&nodes, "button");
        let path = ancestry(&nodes, button.range.start);
        let mut description = describe(button);
        add_stimulus_properties(&mut description, &path, &facts);
        let data = labels_in(&description, DATA_GROUP);
        for label in [
            "data-search-target",
            "data-clipboard-target",
            "data-search-item-id-param",
        ] {
            assert!(data.contains(&label.to_string()), "{label} in {data:?}");
        }
        assert_eq!(
            stimulus_action_controllers("keydown.enter->search#submit:prevent clipboard#copy"),
            ["search", "clipboard"]
        );

        let controller = facts.stimulus_controller("search").unwrap();
        assert_eq!(stimulus_actions("button", controller), ["search#submit"]);
        assert_eq!(
            stimulus_actions("div", controller),
            ["click->search#submit"]
        );
        assert_eq!(dasherize("refreshInterval"), "refresh-interval");
    }

    #[test]
    fn test_attribute_groups() {
        for (name, group) in [
            ("id", "Identity"),
            ("href", "Link and Source"),
            ("placeholder", "Form"),
            ("alt", "Media"),
            ("tabindex", "Behavior"),
            ("data-turbo-frame", DATA_GROUP),
            ("data-controller", DATA_GROUP),
            ("data-search-target", DATA_GROUP),
            ("aria-label", "Accessibility"),
            ("role", "Accessibility"),
            ("x-data", "Other Attributes"),
        ] {
            assert_eq!(attribute_group(name), group, "{name}");
        }
        // Every attribute the catalog lists for any element has a group.
        let mut lists = vec![
            catalog::GLOBAL_ATTRIBUTES,
            catalog::ACCESSIBILITY_ATTRIBUTES,
            catalog::HOTWIRE_ATTRIBUTES,
        ];
        for tag in [
            "a", "img", "input", "button", "form", "textarea", "select", "option", "label",
            "video", "audio", "iframe", "link", "script", "meta", "details", "dialog", "table",
            "td", "th", "ol", "li", "time", "progress", "meter", "source", "track", "object",
        ] {
            lists.push(catalog::tag_attributes(tag));
        }
        let ungrouped = lists
            .iter()
            .flat_map(|list| list.iter())
            .filter(|def| attribute_group(def.name) == "Other Attributes")
            .map(|def| def.name)
            .collect::<Vec<_>>();
        assert!(ungrouped.is_empty(), "{ungrouped:?}");
    }

    #[test]
    fn test_data_attribute_name() {
        assert_eq!(
            data_attribute_name("confirm").as_deref(),
            Some("data-confirm")
        );
        assert_eq!(
            data_attribute_name(" data-turbo-confirm ").as_deref(),
            Some("data-turbo-confirm")
        );
        assert_eq!(
            data_attribute_name("Toggle_Target").as_deref(),
            Some("data-toggle-target")
        );
        assert_eq!(data_attribute_name("data-"), None);
        assert_eq!(data_attribute_name("  "), None);
    }

    #[test]
    fn test_toggle_class() {
        assert_eq!(toggle_class("", "notice"), "notice");
        assert_eq!(toggle_class("big notice", "notice"), "big");
        assert_eq!(toggle_class("big", "notice"), "big notice");
    }

    #[test]
    fn test_page_elements_and_styles() {
        let view = r#"<%= form_with model: customer do |form| %>
  <%= form.label :name %>
  <%= form.text_field :name, placeholder: "Your name", required: true %>
  <%= form.hidden_field :token %>
  <% if customer.persisted? %>
    <%= form.submit "Save", class: "primary" %>
  <% end %>
<% end %>"#;
        let nodes = parse_view(view).unwrap_or_default();
        let mut tree = css::ElementTree::default();
        let html = tree.add(None, "html", Vec::new());
        let body = tree.add(Some(html), "body", Vec::new());
        let mut elements = HashMap::default();
        add_page_elements(&mut tree, &mut elements, &nodes, Some(body));
        assert_eq!(
            tree.elements
                .iter()
                .map(|element| (element.tag.as_str(), element.parent))
                .collect::<Vec<_>>(),
            [
                ("html", None),
                ("body", Some(0)),
                ("form", Some(1)),
                ("label", Some(2)),
                ("input", Some(2)),
                ("input", Some(2)),
                // The `if` puts the submit straight in the form.
                ("input", Some(2)),
            ]
        );
        assert_eq!(tree.attribute(4, "type"), Some("text"));
        assert_eq!(tree.attribute(4, "name"), Some("name"));
        assert_eq!(tree.attribute(4, "placeholder"), Some("Your name"));
        assert_eq!(tree.attribute(4, "required"), Some(""));
        assert_eq!(tree.attribute(5, "type"), Some("hidden"));
        assert_eq!(tree.attribute(6, "type"), Some("submit"));
        assert_eq!(tree.attribute(6, "class"), Some("primary"));

        let page = css::PageStyles::with_stylesheet(
            "body { display: grid; grid-template-columns: 1fr min(45rem, 90%) 1fr }
             body > * { grid-column: 2 }
             body > form { grid-column: 1 / -1 }
             input[type=submit].primary { background: rebeccapurple }",
        );
        let environment = css::Environment {
            viewport_width: 1000.,
            viewport_height: 800.,
            dark: false,
        };
        let styles = page.compute(&tree, &environment);
        let style = |index: usize| &styles.computed[index];
        match grid_plan(style(1), content_width(style(1), 1000.)) {
            GridPlan::Centered(width) => assert_eq!(width, 720.),
            GridPlan::Columns(columns) => panic!("expected a centered column, got {columns}"),
        }
        assert!(spans_every_column(style(2)));
        assert_eq!(style(3).display, css::Display::Inline);
        assert_eq!(style(4).display, css::Display::InlineBlock);
        assert_eq!(style(5).display, css::Display::None);
        assert_eq!(
            Hsla::from(style(6).background_color),
            Hsla::from(gpui::rgb(0x663399))
        );
        assert!(matches!(
            control_of(&nodes[0].children[1]),
            Some(Control::Field { text, placeholder: true, .. }) if text == "Your name"
        ));
    }

    #[test]
    fn test_link_route_and_yield() {
        let Ok(nodes) = parse_view(
            "<%= link_to \"Edit\", edit_customer_path(@customer) %>\n<%= link_to root_path do %>Home<% end %>\n<%= render \"form\" %>\n<main><%= yield %></main>",
        ) else {
            panic!("the view should parse");
        };
        let routes = nodes.iter().map(link_route).collect::<Vec<_>>();
        assert_eq!(
            routes.first().cloned().flatten().as_deref(),
            Some("edit_customer")
        );
        assert!(routes.contains(&Some("root".to_string())));
        assert!(nodes.iter().any(
            |node| node.helper().is_some_and(|call| call.name == "render")
                && link_route(node).is_none()
        ));
        let main = find(&nodes, &|node| node.tag().as_deref() == Some("main"));
        assert!(main.is_some_and(contains_yield));
        assert!(!nodes.first().is_some_and(contains_yield));
    }

    #[test]
    fn test_heading_level() {
        let text = "<div>\n  <h1 class=\"title\">Customers <%= count %></h1>\n</div>";
        let Ok(nodes) = parse_view(text) else {
            panic!("the view should parse");
        };
        let Some(heading) = find(&nodes, &|node| node.tag().as_deref() == Some("h1")) else {
            panic!("the view should have a heading");
        };
        let Some(edit) = rename_element(text, heading, "h3") else {
            panic!("a heading should be renamed");
        };
        assert_eq!(
            apply(text, &edit),
            "<div>\n  <h3 class=\"title\">Customers <%= count %></h3>\n</div>"
        );
        let level = describe(heading)
            .properties
            .into_iter()
            .find(|property| property.target == PropertyTarget::Tag)
            .map(|property| property.value);
        assert_eq!(level.as_deref(), Some("h1"));
        let Some(paragraph) = parse_view("<p>Text</p>").ok() else {
            panic!("the view should parse");
        };
        assert!(paragraph.first().is_some_and(|node| {
            describe(node)
                .properties
                .iter()
                .all(|property| property.target != PropertyTarget::Tag)
        }));
    }

    #[test]
    fn test_placeholders() {
        let Ok(nodes) = parse_view("<%= link_to \"Text\", path %>") else {
            panic!("the view should parse");
        };
        let Some(node) = nodes.first() else {
            panic!("the view should have a node");
        };
        let placeholders = describe(node)
            .properties
            .into_iter()
            .filter(is_placeholder)
            .map(|property| property.target)
            .collect::<Vec<_>>();
        assert_eq!(
            placeholders,
            [
                PropertyTarget::Argument(ArgumentSlot::Positional(0)),
                PropertyTarget::Argument(ArgumentSlot::Positional(1)),
            ]
        );
    }

    #[test]
    fn test_choice_text() {
        let attribute = PropertyTarget::Attribute("href".into());
        let argument = PropertyTarget::Argument(ArgumentSlot::Positional(0));
        assert_eq!(
            choice_text(&attribute, &Choice::Ruby("root_path".into())).as_deref(),
            Some("<%= root_path %>")
        );
        assert_eq!(
            choice_text(&attribute, &Choice::Text("_blank".into())).as_deref(),
            Some("_blank")
        );
        assert_eq!(
            choice_text(&argument, &Choice::Text("customers/form".into())).as_deref(),
            Some("\"customers/form\"")
        );
        assert_eq!(
            choice_text(&argument, &Choice::Ruby("customers_path".into())).as_deref(),
            Some("customers_path")
        );
        assert_eq!(
            choice_text(&PropertyTarget::Ruby, &Choice::Text("x".into())),
            None
        );
    }

    #[test]
    fn test_length_units() {
        assert_eq!(with_length_units("margin-top", "5", ""), "5rem");
        assert_eq!(with_length_units("margin-top", "5", "12px"), "5px");
        assert_eq!(with_length_units("margin-top", "1.5em", ""), "1.5em");
        assert_eq!(with_length_units("margin-top", "0", ""), "0");
        assert_eq!(with_length_units("margin", "1 auto", ""), "1rem auto");
        assert_eq!(with_length_units("line-height", "1.5", ""), "1.5");
        assert_eq!(with_length_units("color", "5", ""), "5");
        assert_eq!(with_length_units("width", "", "2rem"), "");
    }

    #[test]
    fn test_stepped_values() {
        assert_eq!(
            stepped_value("margin-top", "", 3.).as_deref(),
            Some("0.75rem")
        );
        assert_eq!(
            stepped_value("margin-top", "0", 1.).as_deref(),
            Some("0.25rem")
        );
        assert_eq!(
            stepped_value("width", "2rem", -1.).as_deref(),
            Some("1.75rem")
        );
        assert_eq!(stepped_value("width", "12px", 2.).as_deref(), Some("14px"));
        assert_eq!(stepped_value("width", "50%", 10.).as_deref(), Some("60%"));
        assert_eq!(stepped_value("opacity", "0.9", 4.).as_deref(), Some("1"));
        assert_eq!(
            stepped_value("line-height", "1.5", 1.).as_deref(),
            Some("1.6")
        );
        assert_eq!(
            stepped_value("font-weight", "400", 10.).as_deref(),
            Some("900")
        );
        assert_eq!(stepped_value("margin", "0 auto", 1.), None);
        assert_eq!(stepped_value("width", "auto", 1.), None);
        assert_eq!(stepped_value("color", "1", 1.), None);
    }

    #[test]
    fn test_error_line() {
        assert_eq!(error_line("Unclosed element (line 12)"), Some(12));
        assert_eq!(error_line("Something went wrong"), None);
    }

    #[test]
    fn test_style_groups() {
        for (name, group) in [
            ("display", "Layout"),
            ("overflow-x", "Layout"),
            ("flex-direction", "Flex and Grid"),
            ("grid-template-columns", "Flex and Grid"),
            ("gap", "Flex and Grid"),
            ("max-width", "Size"),
            ("object-fit", "Size"),
            ("margin-top", "Spacing"),
            ("font-size", "Text"),
            ("text-align", "Text"),
            ("color", "Text"),
            ("background-color", "Background"),
            ("border-radius", "Border"),
            ("outline-offset", "Border"),
            ("box-shadow", "Effects"),
            ("transform-origin", "Effects"),
            ("cursor", "Interaction"),
            ("--accent", "Other"),
        ] {
            assert_eq!(style_group(name), group, "{name}");
        }
        assert!(
            catalog::CSS_PROPERTIES
                .iter()
                .all(|def| style_group(def.name) != "Other"),
            "every listed property has a group"
        );
    }
}
