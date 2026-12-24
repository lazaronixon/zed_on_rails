use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    WeakEntity, Window,
};
use std::rc::Rc;

use ui::{Modal, ModalFooter, ModalHeader, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    command_preview, run_rails_command,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// What `rails generate <generator> --help` says the generator takes.
#[derive(Debug, Default, PartialEq)]
pub struct GeneratorHelp {
    /// The positional arguments from the usage line, such as `NAME`.
    pub arguments: Vec<GeneratorArgument>,
    pub option_groups: Vec<GeneratorOptionGroup>,
}

#[derive(Debug, PartialEq)]
pub struct GeneratorArgument {
    /// How the usage line names it, such as `NAME` or `field[:type][:index] field[:type][:index]`.
    pub name: String,
    pub required: bool,
}

#[derive(Debug, PartialEq)]
pub struct GeneratorOptionGroup {
    /// The heading, such as `Options` or `ActiveRecord options`.
    pub title: String,
    pub options: Vec<GeneratorOption>,
}

#[derive(Debug, PartialEq)]
pub struct GeneratorOption {
    /// The long flag, such as `--queue`.
    pub flag: String,
    /// The value it takes, such as `QUEUE`, or `None` for a boolean flag.
    pub value_name: Option<String>,
    pub description: String,
    pub default: Option<String>,
    pub possible_values: Vec<String>,
}

impl GeneratorOption {
    fn is_boolean(&self) -> bool {
        self.value_name.is_none()
    }

    fn default_enabled(&self) -> bool {
        self.default.as_deref() == Some("true")
    }
}

/// Reads the output of `rails generate <generator> --help`, which looks like:
///
/// ```text
/// Usage:
///   bin/rails generate job NAME [options]
///
/// Options:
///       [--queue=QUEUE]  # The queue name for the generated job
///                        # Default: default
///
/// Description:
///     Generates a new job.
/// ```
pub fn parse_generator_help(generator: &str, help: &str) -> GeneratorHelp {
    let mut parsed = GeneratorHelp::default();
    let usage_prefix = format!("generate {generator}");
    let mut section = "";

    for line in help.lines() {
        if !line.is_empty() && !line.starts_with(char::is_whitespace) {
            section = line.trim_end_matches(':');
            if section.ends_with("options") || section == "Options" {
                parsed.option_groups.push(GeneratorOptionGroup {
                    title: section.to_string(),
                    options: Vec::new(),
                });
            }
            continue;
        }
        let trimmed = line.trim();
        if section == "Usage" {
            if let Some((_, rest)) = trimmed.split_once(&usage_prefix) {
                parsed.arguments = parse_usage_arguments(rest);
            }
        } else if section.ends_with("options") || section == "Options" {
            let Some(group) = parsed.option_groups.last_mut() else {
                continue;
            };
            parse_option_line(trimmed, &mut group.options);
        }
    }
    parsed
        .option_groups
        .retain(|group| !group.options.is_empty());
    parsed
}

/// Splits the usage line after the generator name into its positional
/// arguments, keeping bracketed groups like `[field[:type] field[:type]]` whole.
fn parse_usage_arguments(usage: &str) -> Vec<GeneratorArgument> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut depth = 0usize;
    for character in usage.chars() {
        match character {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if character.is_whitespace() && depth == 0 {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
        } else {
            token.push(character);
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }

    tokens
        .into_iter()
        .filter(|token| token != "[options]")
        .map(|token| match token.strip_prefix('[') {
            Some(inner) => GeneratorArgument {
                name: inner.strip_suffix(']').unwrap_or(inner).to_string(),
                required: false,
            },
            None => GeneratorArgument {
                name: token,
                required: true,
            },
        })
        .collect()
}

/// Reads one line of an options section: either a new option, such as
/// `-t, [--test-framework=NAME]  # Test framework to be invoked`, or a
/// continuation such as `# Default: test_unit` for the option before it.
fn parse_option_line(line: &str, options: &mut Vec<GeneratorOption>) {
    if let Some(continuation) = line.strip_prefix('#') {
        let Some(option) = options.last_mut() else {
            return;
        };
        let continuation = continuation.trim();
        if let Some(default) = continuation.strip_prefix("Default:") {
            option.default = Some(default.trim().to_string());
        } else if let Some(values) = continuation.strip_prefix("Possible values:") {
            option.possible_values = values
                .split(',')
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect();
        } else if !continuation.is_empty() {
            option.description.push(' ');
            option.description.push_str(continuation);
        }
        return;
    }

    let (flags, description) = line.split_once('#').unwrap_or((line, ""));
    let long_flags: Vec<&str> = flags
        .split(',')
        .map(|flag| flag.trim().trim_start_matches('[').trim_end_matches(']'))
        .filter(|flag| flag.starts_with("--"))
        .collect();
    // An alias such as `--db` can come before the flag that names the value,
    // as in `--db, [--database=DATABASE]`.
    let Some(&long_flag) = long_flags
        .iter()
        .find(|flag| flag.contains('='))
        .or(long_flags.first())
    else {
        return;
    };
    let (flag, value_name) = match long_flag.split_once('=') {
        Some((flag, value_name)) => (flag, Some(value_name.to_string())),
        None => (long_flag, None),
    };
    options.push(GeneratorOption {
        flag: flag.to_string(),
        value_name,
        description: description.trim().to_string(),
        default: None,
        possible_values: Vec::new(),
    });
}

/// A readable label from a name in the help output, used for options that
/// have no description: `NAME` becomes "Name", and a repeated one such as
/// `action action` becomes "Actions".
pub fn argument_label(name: &str) -> String {
    let first_word = name.split_whitespace().next().unwrap_or(name);
    let word = first_word
        .split(['[', ':', ']'])
        .find(|part| !part.is_empty())
        .unwrap_or(first_word)
        .to_lowercase()
        .replace('_', " ");
    let mut label: String = word
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .chain(word.chars().skip(1))
        .collect();
    if name.split_whitespace().count() > 1 {
        label.push('s');
    }
    label
}

/// The label for an option: its description.
fn option_label(option: &GeneratorOption) -> String {
    if option.description.is_empty() {
        argument_label(option.flag.trim_start_matches("--"))
    } else {
        option.description.clone()
    }
}

/// What the user entered for one option.
pub enum OptionValue {
    Boolean(bool),
    Text(String),
}

/// Arguments for `bin/rails`, unquoted: `generate <generator>`, the positional
/// arguments split like a shell would, then each option that differs from its default.
pub fn generator_form_arguments(
    generator: &str,
    positional: &[String],
    options: &[(&GeneratorOption, OptionValue)],
) -> Vec<String> {
    let mut arguments = vec!["generate".to_string(), generator.to_string()];
    for value in positional {
        match shlex::split(value) {
            Some(words) => arguments.extend(words),
            None => arguments.extend(value.split_whitespace().map(str::to_string)),
        }
    }
    for (option, value) in options {
        match value {
            OptionValue::Boolean(enabled) if *enabled != option.default_enabled() => {
                if *enabled {
                    arguments.push(option.flag.clone());
                } else {
                    let name = option.flag.trim_start_matches("--");
                    arguments.push(format!("--no-{name}"));
                }
            }
            OptionValue::Text(text)
                if !text.trim().is_empty() && option.default.as_deref() != Some(text.trim()) =>
            {
                arguments.push(format!("{}={}", option.flag, text.trim()));
            }
            _ => {}
        }
    }
    arguments
}

enum OptionControl {
    Switch(bool),
    Input(Entity<InputField>),
    /// The chosen one of the option's possible values; empty leaves the option out.
    Choice(String),
}

/// A dialog for one generator, built from its `--help` output: its fields,
/// then each group of options.
pub(crate) struct GeneratorForm {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    generator: String,
    help: GeneratorHelp,
    argument_inputs: Vec<Entity<InputField>>,
    /// One control per option, in the order of `help.option_groups`.
    option_controls: Vec<OptionControl>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl GeneratorForm {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        generator: String,
        help: GeneratorHelp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let argument_inputs: Vec<Entity<InputField>> = help
            .arguments
            .iter()
            .enumerate()
            .map(|(position, argument)| {
                // The usage line only shows what an argument looks like, not
                // what it means, so the label stays neutral and the usage
                // text becomes the placeholder.
                let label = if argument.required {
                    format!("Argument {}", position + 1)
                } else {
                    format!("Argument {} (optional)", position + 1)
                };
                cx.new(|cx| {
                    InputField::new(window, cx, &argument.name)
                        .label(label)
                        .tab_index(0)
                })
            })
            .collect();
        let option_controls = help
            .option_groups
            .iter()
            .flat_map(|group| &group.options)
            .map(|option| {
                if option.is_boolean() {
                    OptionControl::Switch(option.default_enabled())
                } else if !option.possible_values.is_empty() {
                    OptionControl::Choice(option.default.clone().unwrap_or_default())
                } else {
                    let placeholder = option.default.clone().unwrap_or_default();
                    OptionControl::Input(
                        cx.new(|cx| InputField::new(window, cx, &placeholder).tab_index(0)),
                    )
                }
            })
            .collect::<Vec<_>>();
        let option_inputs = option_controls.iter().filter_map(|control| match control {
            OptionControl::Input(input) => Some(input),
            _ => None,
        });
        let subscriptions = settings_layout::redraw_on_edit(
            argument_inputs.iter().chain(option_inputs),
            window,
            cx,
        );
        Self {
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            generator,
            help,
            argument_inputs,
            option_controls,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn positional_values(&self, cx: &App) -> Vec<String> {
        self.argument_inputs
            .iter()
            .map(|input| input.read(cx).text(cx))
            .collect()
    }

    /// Names the first required field left empty, if any.
    fn missing_field_error(&self, cx: &App) -> Option<SharedString> {
        let positional = self.positional_values(cx);
        let position = self
            .help
            .arguments
            .iter()
            .zip(&positional)
            .position(|(argument, value)| argument.required && value.trim().is_empty())?;
        Some(format!("Argument {} is required.", position + 1).into())
    }

    fn command(&self, cx: &App) -> Result<Vec<String>, SharedString> {
        if let Some(error) = self.missing_field_error(cx) {
            return Err(error);
        }
        let positional = self.positional_values(cx);
        let options: Vec<(&GeneratorOption, OptionValue)> = self
            .help
            .option_groups
            .iter()
            .flat_map(|group| &group.options)
            .zip(&self.option_controls)
            .map(|(option, control)| {
                let value = match control {
                    OptionControl::Switch(enabled) => OptionValue::Boolean(*enabled),
                    OptionControl::Input(input) => OptionValue::Text(input.read(cx).text(cx)),
                    OptionControl::Choice(choice) => OptionValue::Text(choice.clone()),
                };
                (option, value)
            })
            .collect();
        Ok(generator_form_arguments(
            &self.generator,
            &positional,
            &options,
        ))
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(error) => {
                self.error = Some(error);
                self.content.scroll_handle().set_offset(Default::default());
                cx.notify();
                return;
            }
        };
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn set_option_control(&mut self, index: usize, control: OptionControl, cx: &mut Context<Self>) {
        if let Some(slot) = self.option_controls.get_mut(index) {
            *slot = control;
            cx.notify();
        }
    }

    /// One row in the style of the settings screen: the option's description
    /// on the left and its control on the right.
    fn render_option(
        &self,
        index: usize,
        option: &GeneratorOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let label = option_label(option);
        let control = match self.option_controls.get(index)? {
            OptionControl::Switch(enabled) => {
                let this = cx.weak_entity();
                Switch::new(("generator-option", index), (*enabled).into())
                    .aria_label(label.clone())
                    .tab_index(0isize)
                    .on_click(move |state, _, cx| {
                        let enabled = *state == ToggleState::Selected;
                        this.update(cx, |this, cx| {
                            this.set_option_control(index, OptionControl::Switch(enabled), cx)
                        })
                        .log_err();
                    })
                    .into_any_element()
            }
            OptionControl::Input(input) => div()
                .w(rems(20.))
                .flex_none()
                .child(input.clone())
                .into_any_element(),
            OptionControl::Choice(choice) => {
                let this = cx.weak_entity();
                let entries = option
                    .possible_values
                    .iter()
                    .map(|value| {
                        let this = this.clone();
                        let chosen = value.clone();
                        DropdownEntry {
                            label: value.clone().into(),
                            on_select: Rc::new(move |_, cx| {
                                let chosen = chosen.clone();
                                this.update(cx, |this, cx| {
                                    this.set_option_control(
                                        index,
                                        OptionControl::Choice(chosen),
                                        cx,
                                    )
                                })
                                .log_err();
                            }),
                        }
                    })
                    .collect();
                let selected_label = if choice.is_empty() {
                    "Choose…".to_string()
                } else {
                    choice.clone()
                };
                settings_layout::dropdown(
                    &format!("generator-option-{index}"),
                    selected_label,
                    entries,
                    window,
                    cx,
                )
            }
        };
        Some(settings_layout::row(label, None, control))
    }
}

impl EventEmitter<DismissEvent> for GeneratorForm {}

impl ModalView for GeneratorForm {}

impl Focusable for GeneratorForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.argument_inputs.first() {
            Some(input) => input.read(cx).focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}

impl Render for GeneratorForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let command = self.command(cx);
        let can_run = command.is_ok();
        let mut items: Vec<AnyElement> = self
            .argument_inputs
            .iter()
            .map(|input| input.clone().into_any_element())
            .collect();
        if let Some(error) = self.error.clone().filter(|_| !can_run) {
            items.push(
                Label::new(error)
                    .size(LabelSize::Small)
                    .color(Color::Error)
                    .into_any_element(),
            );
        }

        let mut index = 0;
        for group in &self.help.option_groups {
            let mut rows = Vec::new();
            for option in &group.options {
                if let Some(row) = self.render_option(index, option, window, cx) {
                    rows.push(row);
                }
                index += 1;
            }
            items.extend(settings_layout::group(group.title.clone(), rows, cx));
        }
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);

        let modal = Modal::new("rails-generator-form", Some(self.content.scroll_handle()))
            .header(
                ModalHeader::new()
                    .headline(format!("Generate {}", self.generator))
                    .show_dismiss_button(true),
            )
            .children(items);

        let footer = ModalFooter::new().end_slot(
            Button::new("generate", "Generate")
                .style(ButtonStyle::Subtle)
                .disabled(!can_run)
                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
        );

        v_flex()
            .key_context("RailsGeneratorForm")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                window.focus_next(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.focus_handle.focus(window, cx);
                    window.focus_next(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                window.focus_prev(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.content.end_focus_handle().focus(window, cx);
                    window.focus_prev(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .elevation_3(cx)
            .w(rems(40.))
            .max_h(rems(44.))
            .child(modal.footer(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOB_HELP: &str = "Usage:
  bin/rails generate job NAME [options]

Options:
      [--skip-namespace]        # Skip namespace (affects only isolated engines)
                                # Default: false
      [--queue=QUEUE]           # The queue name for the generated job
                                # Default: default
  -t, [--test-framework=NAME]   # Test framework to be invoked
                                # Default: test_unit

ActiveRecord options:
        [--timestamps], [--no-timestamps], [--skip-timestamps]  # Indicates when to generate timestamps
                                                                # Default: true
  --db, [--database=DATABASE]                                   # The database for your migration.

Description:
    Generates a new job. Pass the job name, either CamelCased or
    under_scored.

    A second paragraph.

Examples:
    `bin/rails generate job checkout`
";

    fn option(
        flag: &str,
        value_name: Option<&str>,
        description: &str,
        default: Option<&str>,
    ) -> GeneratorOption {
        GeneratorOption {
            flag: flag.to_string(),
            value_name: value_name.map(str::to_string),
            description: description.to_string(),
            default: default.map(str::to_string),
            possible_values: Vec::new(),
        }
    }

    #[test]
    fn test_parse_generator_help() {
        let help = parse_generator_help("job", JOB_HELP);
        assert_eq!(
            help.arguments,
            [GeneratorArgument {
                name: "NAME".to_string(),
                required: true,
            }]
        );
        assert_eq!(
            help.option_groups,
            [
                GeneratorOptionGroup {
                    title: "Options".to_string(),
                    options: vec![
                        option(
                            "--skip-namespace",
                            None,
                            "Skip namespace (affects only isolated engines)",
                            Some("false"),
                        ),
                        option(
                            "--queue",
                            Some("QUEUE"),
                            "The queue name for the generated job",
                            Some("default"),
                        ),
                        option(
                            "--test-framework",
                            Some("NAME"),
                            "Test framework to be invoked",
                            Some("test_unit"),
                        ),
                    ],
                },
                GeneratorOptionGroup {
                    title: "ActiveRecord options".to_string(),
                    options: vec![
                        option(
                            "--timestamps",
                            None,
                            "Indicates when to generate timestamps",
                            Some("true"),
                        ),
                        option(
                            "--database",
                            Some("DATABASE"),
                            "The database for your migration.",
                            None,
                        ),
                    ],
                },
            ]
        );
    }

    #[test]
    fn test_argument_label() {
        assert_eq!(argument_label("NAME"), "Name");
        assert_eq!(
            argument_label("field[:type][:index] field[:type][:index]"),
            "Fields"
        );
        assert_eq!(argument_label("action action"), "Actions");
        assert_eq!(argument_label("test-framework"), "Test-framework");
    }

    #[test]
    fn test_parse_usage_arguments() {
        assert_eq!(
            parse_usage_arguments(" NAME [field[:type][:index] field[:type][:index]] [options]"),
            [
                GeneratorArgument {
                    name: "NAME".to_string(),
                    required: true,
                },
                GeneratorArgument {
                    name: "field[:type][:index] field[:type][:index]".to_string(),
                    required: false,
                },
            ]
        );
        assert_eq!(parse_usage_arguments(" [options]"), []);
    }

    #[test]
    fn test_generator_form_arguments() {
        let skip_namespace = option("--skip-namespace", None, "", Some("false"));
        let timestamps = option("--timestamps", None, "", Some("true"));
        let queue = option("--queue", Some("QUEUE"), "", Some("default"));
        let parent = option("--parent", Some("PARENT"), "", None);
        assert_eq!(
            generator_form_arguments(
                "migration",
                &[
                    "add_title_to_posts".to_string(),
                    "title:string \"body:text\"".to_string(),
                ],
                &[
                    (&skip_namespace, OptionValue::Boolean(true)),
                    (&timestamps, OptionValue::Boolean(false)),
                    (&queue, OptionValue::Text(" low ".to_string())),
                    (&parent, OptionValue::Text(String::new())),
                ],
            ),
            [
                "generate",
                "migration",
                "add_title_to_posts",
                "title:string",
                "body:text",
                "--skip-namespace",
                "--no-timestamps",
                "--queue=low",
            ]
        );
        assert_eq!(
            generator_form_arguments(
                "job",
                &["cleanup".to_string()],
                &[(&queue, OptionValue::Text("default".to_string()))],
            ),
            ["generate", "job", "cleanup"]
        );
    }
}
