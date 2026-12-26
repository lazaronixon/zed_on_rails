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
    /// The first paragraph of the help's description, on one line.
    pub description: String,
}

/// The option groups every generator shares, which are about how Thor runs
/// rather than what the generator makes; `--pretend` and `--force` are
/// offered as the Run group's switches instead.
const RUNNER_OPTION_GROUPS: &[&str] = &["Runtime options", "Rails options"];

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
        } else if section == "Description" {
            // Only the first paragraph, which says what the generator makes.
            if trimmed.is_empty() {
                if !parsed.description.is_empty() {
                    section = "";
                }
            } else {
                if !parsed.description.is_empty() {
                    parsed.description.push(' ');
                }
                parsed.description.push_str(trimmed);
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

/// The title for an option, from its flag: `--test-framework` becomes
/// "Test framework".
fn option_title(option: &GeneratorOption) -> String {
    argument_label(&option.flag.trim_start_matches("--").replace('-', "_"))
}

/// What an option's row says under its title: Thor's description, as a
/// sentence, and its default.
fn option_description(option: &GeneratorOption) -> String {
    let mut description = option.description.trim().trim_end_matches('.').to_string();
    if let Some(first) = description.get(..1) {
        description = format!("{}{}", first.to_uppercase(), &description[1..]);
    }
    if !description.is_empty() {
        description.push('.');
    }
    match option.default.as_deref() {
        Some(default) if !option.is_boolean() && !default.is_empty() => {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(&format!("Leave empty for {default}."));
        }
        _ => {}
    }
    description
}

/// What an argument's row says under its title, and its placeholder.
fn argument_text(generator: &str, argument: &GeneratorArgument) -> (String, String) {
    let optional = if argument.required {
        ""
    } else {
        " Leave empty for none."
    };
    if argument.name.contains(":type") {
        (
            format!("Each as name:type, such as title:string or user:references.{optional}"),
            "title:string body:text".to_string(),
        )
    } else if argument.name.eq_ignore_ascii_case("NAME") {
        (
            format!("The {generator}'s name, in snake_case or CamelCase.{optional}"),
            argument_label(&argument.name).to_lowercase(),
        )
    } else {
        (
            format!("Written as {}.{optional}", argument.name),
            argument.name.clone(),
        )
    }
}

/// A generator's name for a dialog's title: `scaffold_controller` becomes
/// "Scaffold Controller".
fn title_case(generator: &str) -> String {
    generator
        .split('_')
        .map(|word| {
            let mut characters = word.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().chain(characters).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
    /// Whether to only list the files it would write, with `--pretend`.
    preview_only: bool,
    /// Whether to overwrite files that exist, with `--force`.
    overwrite: bool,
    /// Whether the footer says why it can't run yet: once a field has
    /// changed or Enter was pressed.
    show_error: bool,
    _subscriptions: Vec<Subscription>,
}

impl GeneratorForm {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        generator: String,
        mut help: GeneratorHelp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        help.option_groups
            .retain(|group| !RUNNER_OPTION_GROUPS.contains(&group.title.as_str()));
        let argument_inputs: Vec<Entity<InputField>> = help
            .arguments
            .iter()
            .map(|argument| {
                let (_, placeholder) = argument_text(&generator, argument);
                cx.new(|cx| InputField::new(window, cx, &placeholder).tab_index(0))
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
        let subscriptions = settings_layout::on_edit(
            argument_inputs.iter().chain(option_inputs),
            |this: &mut Self| this.show_error = true,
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
            preview_only: false,
            overwrite: false,
            show_error: false,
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
        let (argument, _) = self
            .help
            .arguments
            .iter()
            .zip(&positional)
            .find(|(argument, value)| argument.required && value.trim().is_empty())?;
        Some(
            format!(
                "Enter the {}.",
                argument_label(&argument.name).to_lowercase()
            )
            .into(),
        )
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
        let mut arguments = generator_form_arguments(&self.generator, &positional, &options);
        if self.preview_only {
            arguments.push("--pretend".to_string());
        }
        if self.overwrite {
            arguments.push("--force".to_string());
        }
        Ok(arguments)
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(_) => {
                self.show_error = true;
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
            self.show_error = true;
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
        let label = option_title(option);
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
                    "Default".to_string()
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
        let description = option_description(option);
        Some(settings_layout::row(
            label,
            (!description.is_empty()).then(|| description.into()),
            control,
        ))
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
        let error = command.as_ref().err().cloned().filter(|_| self.show_error);
        let argument_rows = self
            .help
            .arguments
            .iter()
            .zip(&self.argument_inputs)
            .map(|(argument, input)| {
                let (description, _) = argument_text(&self.generator, argument);
                settings_layout::row(
                    argument_label(&argument.name),
                    Some(description.into()),
                    settings_layout::text_input(input),
                )
            })
            .collect::<Vec<_>>();
        let mut items = if argument_rows.is_empty() {
            Vec::new()
        } else {
            settings_layout::group("Generator", argument_rows, cx)
        };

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
        let this = cx.weak_entity();
        items.extend(settings_layout::group(
            "Run",
            vec![
                settings_layout::row(
                    "Preview only",
                    Some("List the files it would write, without writing them.".into()),
                    settings_layout::switch(
                        "generator-preview-only",
                        self.preview_only,
                        this.clone(),
                        |this: &mut Self, on| this.preview_only = on,
                    ),
                ),
                settings_layout::row(
                    "Overwrite existing files",
                    Some("Replace files that exist instead of asking about each.".into()),
                    settings_layout::switch(
                        "generator-overwrite",
                        self.overwrite,
                        this,
                        |this: &mut Self, on| this.overwrite = on,
                    ),
                ),
            ],
            cx,
        ));
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);

        let mut header = ModalHeader::new()
            .headline(format!("Generate {}", title_case(&self.generator)))
            .show_dismiss_button(true);
        if !self.help.description.is_empty() {
            header = header.description(self.help.description.clone());
        }
        let modal = Modal::new("rails-generator-form", Some(self.content.scroll_handle()))
            .header(header)
            .children(items);

        let footer = ModalFooter::new()
            .start_slot::<Label>(error.map(settings_layout::error_label))
            .end_slot(
                h_flex()
                    .gap_1()
                    .child(settings_layout::documentation_button(
                        settings_layout::guide_url("command_line.html#bin-rails-generate"),
                    ))
                    .child(
                        Button::new("generate", "Generate")
                            .style(ButtonStyle::Subtle)
                            .disabled(!can_run)
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    ),
            );

        v_flex()
            .key_context("RailsGeneratorForm")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, false, window, cx);
            }))
            .elevation_3(cx)
            .w(settings_layout::dialog_width())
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
    fn test_help_text() {
        let help = parse_generator_help("job", JOB_HELP);
        assert_eq!(
            help.description,
            "Generates a new job. Pass the job name, either CamelCased or under_scored."
        );
        let test_framework = option(
            "--test-framework",
            Some("NAME"),
            "Test framework to be invoked",
            Some("test_unit"),
        );
        assert_eq!(option_title(&test_framework), "Test framework");
        assert_eq!(
            option_description(&test_framework),
            "Test framework to be invoked. Leave empty for test_unit."
        );
        assert_eq!(title_case("scaffold_controller"), "Scaffold Controller");
        let (description, placeholder) = argument_text(
            "job",
            &GeneratorArgument {
                name: "NAME".to_string(),
                required: true,
            },
        );
        assert_eq!(description, "The job's name, in snake_case or CamelCase.");
        assert_eq!(placeholder, "name");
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
