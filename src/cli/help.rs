use std::fmt::Write;

use clap::CommandFactory;
use schemars::schema_for;
use serde_json::{Value, json};

use super::manual::{Manual, Notes};
use crate::app::{Catalog, InputSchema, Map, Operation, Plan, Project, Workflow, protocol};
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

const CHECKS: &str = r#"{"format":1,"nodes":{"format":[{"exit":0}],"test":[{"exit":0}]}}"#;
const ARTICLE: &str = r#"{"format":1,"nodes":{
  "left":[{"response":{"status":"completed","message":"OK","outputs":{"notes":"History"}}}],
  "right":[{"response":{"status":"completed","message":"OK","outputs":{"notes":"Use"}}}],
  "article/write":[
    {"response":{"status":"completed","message":"Draft","outputs":{"draft":"article.txt"}}},
    {"response":{"status":"completed","message":"Corrected","outputs":{"draft":"article.txt"}}}],
  "facts":[
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}},
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}}],
  "review":[
    {"response":{"status":"completed","message":"Add a date","outputs":{"accepted":false}}},
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}}],
  "recheck":[{"response":{"status":"completed","message":"The date is there","outputs":{"accepted":true}}}],
  "approve":[{"answer":"approve"}],
  "export":[{"response":{"status":"completed","message":"Export"}}]
}}"#;

// Clap owns the argument grammar, command descriptions and examples.
// Keep the extra reference fields in the JSON contract, outside the parser.
fn notes(locale: &Locale) -> Notes {
    let keys = super::keys::table(locale);
    let active = locale.text(&super::active_queue());
    Manual::new(locale).notes(&[
        ("keys", &keys),
        ("demos", &super::examples::names()),
        ("active", &active),
        ("checks", CHECKS),
        ("article", ARTICLE),
    ])
}

// The parser is declared in English. Its texts are catalog keys.
fn translated(locale: &Locale, mut cmd: clap::Command) -> clap::Command {
    let phrase = |text: &clap::builder::StyledStr| locale.phrase(&text.to_string()).to_owned();
    if let Some(about) = cmd.get_about().map(phrase) {
        cmd = cmd.about(about);
    }
    if let Some(help) = cmd.get_before_help().map(phrase) {
        cmd = cmd.before_help(help);
    }
    cmd.mut_args(|arg| match arg.get_help().map(phrase) {
        Some(help) => arg.help(help),
        None => arg,
    })
    .mut_subcommands(|cmd| translated(locale, cmd))
}

fn reference(locale: &Locale, scenarios: &[&str]) -> clap::Command {
    let notes = notes(locale);
    translated(locale, super::Args::command())
        .mut_subcommands(|cmd| page(locale, cmd, &notes, scenarios))
}

fn page(locale: &Locale, cmd: clap::Command, notes: &Notes, scenarios: &[&str]) -> clap::Command {
    if cmd.is_hide_set() {
        return cmd;
    }
    let topic = cmd.get_name();
    let command = cmd.get_after_help().unwrap();
    let mut text = tr!(locale, "Example  {command}", command);
    text.push('\n');

    for (field, value) in notes.command(topic).as_object().unwrap() {
        if matches!(topic, "run" | "resume" | "retry") && field == "keys" {
            let screen = tr!(
                locale,
                "In an interactive terminal the driver opens a screen. {stop} performs stop, {detach} leaves the work in the background and frees the terminal. The keys are in ap get watch.",
                stop = super::keys::STOP.0,
                detach = super::keys::DETACH.0
            );
            writeln!(text, "{screen}").unwrap();
        } else if let Some(note) = value.as_str() {
            if matches!(topic, "available" | "add" | "move" | "remove") {
                text.push('\n');
            }
            writeln!(text, "{note}").unwrap();
        }
    }

    if topic == "simulate" && !scenarios.is_empty() {
        writeln!(text, "{}", tr!(locale, "Scenarios (--scenario)")).unwrap();
        for row in scenarios.chunks(3) {
            writeln!(text, "  {}", row.join("  ")).unwrap();
        }
    }
    let more = format!("autopilot get {topic} --json");
    text.push_str(&tr!(locale, "More — {command}", command = more));

    cmd.help_template("{about}\n{usage-heading} {usage}\n{all-args}{after-help}")
        .after_help(text)
}

pub(crate) fn parse(
    locale: &Locale,
    argv: &mut [std::ffi::OsString],
    scenarios: &[&str],
) -> Result<super::Args, clap::Error> {
    use clap::{FromArgMatches, error::ErrorKind};

    // Clap checks subcommand constraints before propagating global flags.
    if argv.len() > 2 && argv[1] == "--json" && !argv[2].to_string_lossy().starts_with('-') {
        argv.swap(1, 2);
    }
    // Only a request for help needs the reference texts.
    let mut matches = super::Args::command()
        .try_get_matches_from(argv.iter())
        .or_else(|e| match e.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
                reference(locale, scenarios).try_get_matches_from(argv.iter())
            }
            _ => Err(e),
        })?;
    super::Args::from_arg_matches_mut(&mut matches)
}

pub(crate) fn local(
    locale: &Locale,
    name: Option<&str>,
    scenarios: &[&str],
) -> Result<String, Message> {
    let mut root = reference(locale, scenarios);
    root.build();
    let cmd = match name {
        None => &mut root,
        Some(name) => root
            .find_subcommand_mut(name)
            .filter(|cmd| !cmd.is_hide_set())
            .ok_or_else(|| msg!("Unknown command {name}. See ap get commands", name))?,
    };
    Ok(cmd.render_help().to_string().trim_end().to_owned())
}

pub(crate) fn get(
    locale: &Locale,
    topic: Option<&str>,
    name: Option<&str>,
    catalog: Option<&Catalog>,
    scenarios: &[&str],
    answers_schema: fn() -> Value,
    machine: bool,
) -> Result<Value, Message> {
    let notes = notes(locale);
    let Some(topic) = topic else {
        return Ok(json!(format!(
            "Autopilot {}\n{}{}\n{}",
            env!("CARGO_PKG_VERSION"),
            Manual::new(locale).guide,
            tr!(
                locale,
                "Exit codes — {codes}.",
                codes = notes.shared("exits")
            ),
            notes.shared("build"),
        )));
    };

    if let Some(suggest) = match topic {
        "workflow" => Some("workflows"),
        "operation" => Some("operations"),
        "agent" => Some("agents"),
        _ => None,
    } {
        let fix = name.map_or_else(|| format!("ap get {suggest}"), |key| lookup(suggest, key));
        return Err(msg!(
            "Unknown topic {topic}. Use {command}",
            topic,
            command = fix
        ));
    }

    let mut root = translated(locale, super::Args::command());
    if let Some(extra) = name
        && !matches!(topic, "workflows" | "operations" | "examples")
    {
        if topic == "commands"
            || root
                .find_subcommand(topic)
                .is_some_and(|cmd| !cmd.is_hide_set())
        {
            return Err(msg!(
                "Extra name {name}. Use ap get {topic}",
                name = format!("{extra:?}"),
                topic
            ));
        }
        return Err(msg!("Unknown topic {topic}. See ap get commands", topic));
    }

    match topic {
        "commands" => {
            let commands: Value = root
                .get_subcommands()
                .filter(|cmd| !cmd.is_hide_set())
                .map(|cmd| {
                    (
                        cmd.get_name().to_owned(),
                        json!(cmd.get_about().unwrap().to_string()),
                    )
                })
                .collect();
            return Ok(commands);
        }
        "examples" => return super::examples::examples(locale, name, machine),
        "workflows" | "operations" => {
            let project = catalog.ok_or(msg!("Open a project with autopilot.toml"))?;
            if machine || name.is_some() {
                return if topic == "workflows" {
                    workflows(locale, project, name)
                } else {
                    operations(locale, project, name, machine)
                };
            }
            let mut text = String::new();
            let first = if topic == "workflows" {
                for (name, g) in &project.graphs {
                    writeln!(
                        text,
                        "{name}  {}",
                        described(locale, &g.source.description).unwrap_or_default()
                    )
                    .unwrap();
                }
                project.graphs.keys().next()
            } else {
                for (uses, def) in &project.definitions {
                    writeln!(
                        text,
                        "{uses}  {}",
                        described(locale, &def.description).unwrap_or_else(|| kind(&def.operation))
                    )
                    .unwrap();
                }
                project.definitions.keys().next()
            };
            if let Some(first) = first {
                let command = lookup(topic, first);
                text.push_str(&tr!(locale, "Card → {command}", command));
            } else {
                text.push_str(&tr!(locale, "The catalogue is empty."));
            }
            return Ok(json!(text));
        }
        _ => {}
    }

    let cmd = root
        .find_subcommand_mut(topic)
        .filter(|cmd| !cmd.is_hide_set())
        .ok_or_else(|| msg!("Unknown topic {topic}. See ap get commands", topic))?;
    let mut data = notes.command(topic).clone();
    data["example"] = json!(cmd.get_after_help().unwrap().to_string());
    let text = local(locale, Some(topic), scenarios)?;
    if !machine {
        return Ok(json!(text));
    }

    root.build();
    let usage = root
        .find_subcommand_mut(topic)
        .unwrap()
        .render_usage()
        .to_string();
    data["usage"] = json!(usage.trim_start_matches("Usage: "));
    data["help"] = json!(text);
    data["exitCodes"] = json!(notes.shared("exits"));
    if let Some(schema) = crate::app::schema::result(topic) {
        data["resultSchema"] = schema;
    }
    match topic {
        "demo" => data["demos"] = super::examples::demos(),
        "plan" => {
            let adapters = crate::app::sources::Adapter::ALL;
            let mut project = json!(schema_for!(Project));
            project["$defs"]["Source"]["properties"]["adapter"]["enum"] =
                json!(adapters.iter().map(|a| a.name).collect::<Vec<_>>());
            project["$defs"]["Source"]["allOf"] = json!(adapters.iter().map(|a| {
                let fields=a.fields.iter().map(|(key,_)|*key).collect::<Vec<_>>();
                json!({"if":{"properties":{"adapter":{"const":a.name}}},
                    "then":{"required":[a.location()],"properties":{"inputs":{"additionalProperties":{"properties":{"from":{"enum":fields}}}}}}})
            }).collect::<Vec<_>>());
            data["sourceAdapters"]=json!(adapters.iter().map(|a| (a.name,json!({"fields":a.fields.iter().copied().collect::<std::collections::BTreeMap<_,_>>(),"requires":a.location(),"requiresGit":false}))).collect::<std::collections::BTreeMap<_,_>>());
            data["schemas"] = json!({"version":crate::app::JSON_VERSION,"project":project,"workflow":schema_for!(Workflow),"plan":schema_for!(Plan)})
        }
        "status" => data["storageVersion"] = json!(crate::app::FORMAT),
        "run" => {
            data["continuation"] = json!(
                r#"Fragments of different requests to an executor. The output names and the paths are examples. For external these fields are at the root of the JSON on stdin. In the common agent packet they are inside request next to request.inputs. The packet also has assignment, outputs (schemas), work, recovery and protocol. The CLI adapter chooses how to pass it through stdin. For example, agy gets one JSON line with a user event and the text of the whole packet in message.content.
For direct, local and Git foreach group artifact outputs each turn gets its own artifactDir relative to workspace. Write under that directory and return a path relative to it, for example "draft.txt". Read inputs and previousOutputs relative to workspace. Other Git steps resolve output paths relative to the worktree.
First turn  {"artifactDir":"dir-1","inputs":{"topic":"Topic"}}
Repair  {"artifactDir":"dir-2","inputs":{"topic":"Topic"},"repair":[{"attemptId":"1:author:1","output":"draft","nodeId":"review","message":"Add an example"}],"previousOutputs":{"draft":{"revision":4,"value":".autopilot-copy-previous-abc"}}}
Retry without a previous output after a submission defect  {"inputs":{"spec":"spec/actual/010-page.md"},"repair":[{"attemptId":"J1:J1/author:2","output":"J1/ship/snapshot.tree","nodeId":"J1/ship/snapshot","message":"The log is missing"}],"previousOutputs":{}}
Answer to blocked  {"artifactDir":"dir-3","inputs":{"topic":"Topic"},"requestId":"Q1-run","answer":"With examples"}
For specs the original inputs.spec is kept. If 010-page.md has already moved, use the full ID 010 to find the only pair spec/archive/010-page.md and spec/archive/010-page-log.md and continue there. Do not create a copy in actual.
repair gives the attemptId of the author of the checked version. The current attemptId is new. For an artifact previousOutputs.draft.value is a relative path to the copy provided. An answer and a repair do not come together."#
            );
            data["response"] = json!(
                r#"external ends the process with code 0 and writes one JSON to stdout. For a check with the single output accepted, for example, {"status":"completed","message":"The check passed","outputs":{"accepted":true}}. The other statuses are blocked with a question and failed with a reason, without outputs. approval is a separate node. If an approval runs in parallel with check D, a refusal of D may remove the ground for the consent after the program is admitted. The program is not restarted. To look after D set after = ["D"] on the approval. An agent answers by the provider schema in the response field. Return exactly the declared outputs without duplicate keys. The built-in author has empty outputs, Git records the worktree."#
            );
            data["schemas"] = json!({"version":1,"request":schema_for!(protocol::Request),"response":schema_for!(protocol::Response)})
        }
        "simulate" => {
            data["scenarios"] = json!(scenarios);
            data["schemas"] = json!({"answers":answers_schema()});
            data["examples"] = json!({
                "competitors":{"format":1,"nodes":{
                    "search":[{"response":{"status":"completed","message":"Found: cli-alpha, cli-beta, cli-gamma","outputs":{"competitors":["cli-alpha","cli-beta","cli-gamma"]}}}],
                    "research/0":[{"response":{"status":"completed","message":"cli-alpha | 60 USD/month | 5 x 12","outputs":{"report":"cli-alpha | 60 USD/month | 5 x 12"}}}],
                    "research/1":[{"response":{"status":"completed","message":"cli-beta | 54 USD/month | 39 + 5 x 3","outputs":{"report":"cli-beta | 54 USD/month | 39 + 5 x 3"}}}],
                    "research/2":[{"response":{"status":"completed","message":"cli-gamma | 49 USD/month | 49 for 5 seats","outputs":{"report":"cli-gamma | 49 USD/month | 49 for 5 seats"}}}],
                    "combine":[{"response":{"status":"completed","message":"Best price: cli-gamma. Save 11 USD/month vs the highest price.","outputs":{"summary":"cli-alpha | 60 USD/month | 5 x 12\ncli-beta | 54 USD/month | 39 + 5 x 3\ncli-gamma | 49 USD/month | 49 for 5 seats\nBest price: cli-gamma. Save 11 USD/month vs the highest price."}}}]
                }},
                "summary":{"format":1,"nodes":{
                    "read/0":[{"response":{"status":"completed","message":"first","outputs":{"record":"bytes: 2"}}}],
                    "read/1":[{"response":{"status":"completed","message":"second","outputs":{"record":"bytes: 3"}}}],
                    "read/2":[{"response":{"status":"completed","message":"third","outputs":{"record":"bytes: 2"}}}],
                    "report":[{"response":{"status":"completed","message":"done","outputs":{"report":"bytes: 2, bytes: 3, bytes: 2"}}}]
                }},
                "checks":serde_json::from_str::<Value>(CHECKS).unwrap(),
                "report-recheck":serde_json::from_str::<Value>(ARTICLE).unwrap(),
            });
        }
        _ => {}
    }

    Ok(data)
}

fn lookup(topic: &str, name: &str) -> String {
    let separator = if name.starts_with('-') { "-- " } else { "" };
    format!(
        "ap get {topic} {separator}{}",
        shlex::try_quote(name).unwrap()
    )
}

fn example_value(schema: &Value) -> Value {
    if let Some(v) = schema
        .get("const")
        .or_else(|| schema["enum"].get(0))
        .or_else(|| schema.get("default"))
    {
        return v.clone();
    }

    if let Some(parts) = schema["allOf"].as_array() {
        for part in parts {
            let candidate = example_value(part);

            if InputSchema::Single(schema.clone())
                .validate(&candidate)
                .is_ok()
            {
                return candidate;
            }
        }
    }

    let target = schema["$ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .and_then(|pointer| schema.pointer(pointer))
        .unwrap_or(schema);

    if let Some(pattern) = target["pattern"].as_str() {
        return json!(pattern.trim_start_matches('^').trim_end_matches('$'));
    }

    match schema["type"].as_str() {
        Some("object") => {
            let mut object = json!({});

            if let Some(required) = schema["required"].as_array() {
                for key in required.iter().filter_map(Value::as_str) {
                    object[key] = example_value(&schema["properties"][key]);
                }
            }
            object
        }
        Some("array") => json!([]),
        Some("integer" | "number") => json!(0),
        Some("boolean") => json!(false),
        Some("null") => Value::Null,
        _ => json!("example"),
    }
}

fn sample(port: &InputSchema) -> Option<Value> {
    port.schemas()
        .iter()
        .map(example_value)
        .find(|v| port.validate(v).is_ok())
}

fn node(locale: &Locale, uses: &str, inputs: &Map<InputSchema>) -> String {
    let mut text = format!("[[nodes]]\nid = \"step\"\nuses = {uses:?}\n");

    for (key, schema) in inputs {
        if !schema.artifact()
            && !schema.artifact_list()
            && let Some(value) = sample(schema)
            && let Ok(literal) = toml::Value::try_from(&value)
        {
            writeln!(text, "inputs.{key:?} = {{ value = {literal} }}").unwrap();
        } else {
            let note = tr!(
                locale,
                "A template. Replace source.port with a link to a suitable output."
            );
            writeln!(text, "# {note}").unwrap();
            writeln!(text, r#"inputs.{key:?} = {{ from = "source.port" }}"#).unwrap();
        }
    }

    text
}

// The built-in operations and graphs describe themselves with catalog phrases.
// The words of a project stay as its author wrote them.
fn described<'a>(locale: &'a Locale, text: &'a Option<String>) -> Option<&'a str> {
    text.as_deref().map(|text| locale.phrase(text))
}

fn workflows(locale: &Locale, catalog: &Catalog, name: Option<&str>) -> Result<Value, Message> {
    let Some(name) = name else {
        return Ok(Value::Array(catalog.graphs.iter().map(|(name,g)|{
            let mut item = json!({"name":name,"description":g.source.description,"inputs":g.source.inputs,"version":g.source.version});
            if let Some(pkg) = &g.package {
                item["package"] = json!(pkg);
            }
            item
        }).collect()));
    };

    let g = catalog.workflow(name)?;
    let mut entry = json!({"name":name,"version":g.source.version,"inputs":g.contract.inputs,"outputs":g.contract.outputs,
        "permissions":tr!(locale, "The plan starts no executors. Before a run check the actions, resources and program permissions in the plan.")});

    if let Some(pkg) = &g.package {
        entry["package"] = json!(crate::app::PackageBinding::new(
            pkg.clone(),
            &catalog.packages[pkg]
        ));
    }

    if let Some(desc) = described(locale, &g.source.description) {
        entry["description"] = json!(desc);
    }

    let uses: Vec<_> = catalog
        .definitions
        .iter()
        .filter_map(|(key, def)| {
            matches!(&def.operation,Operation::Workflow{workflow} if workflow==name).then_some(key)
        })
        .collect();

    entry["uses"] = json!(uses);
    entry["nodes"] = g
        .source
        .nodes
        .iter()
        .map(|node| (node.id.clone(), json!(node.uses)))
        .collect();

    let delivery = catalog.requires_assignment(name);
    entry["direct"] = json!(!delivery);
    if delivery {
        entry["permissions"] = json!(tr!(
            locale,
            "Only from a Git queue. Acceptance into the run journal without updating a branch."
        ));
    }
    if catalog.config.milestones.iter().any(|m| m.workflow == name) {
        let mut notes = vec![tr!(
            locale,
            "The queue starts this audit automatically after a full milestones group."
        )];
        if g.contract.inputs.contains_key("base") {
            notes.push(tr!(
                locale,
                "base is the SHA the first accepted job in the group continued."
            ));
        }
        if g.contract.inputs.contains_key("head") {
            notes.push(tr!(
                locale,
                "head is the SHA of the last job accepted in the group."
            ));
        }
        entry["assignment"] = json!(notes.join(" "));
        entry["example"] = json!("autopilot plan");
        return Ok(entry);
    }

    let mut input = String::new();
    for (name, schema) in &g.contract.inputs {
        let value = match sample(schema) {
            Some(Value::String(s)) if !schema.artifact() => s,
            Some(value) if !schema.artifact() => value.to_string(),
            _ => {
                entry["template"] = json!(tr!(
                    locale,
                    "Put in a value by the inputs schema, for artifact give a relative path to a file."
                ));
                if schema.artifact() {
                    "file.txt".into()
                } else {
                    "<value>".into()
                }
            }
        };
        write!(
            input,
            " --input='{name}={}'",
            value.replace('\'', "'\"'\"'")
        )
        .unwrap();
    }
    if delivery {
        entry["assignment"] = json!(tr!(
            locale,
            "The Git queue provides the base and the working directory."
        ));
        let source = catalog
            .config
            .sources
            .iter()
            .find(|(_, src)| catalog.check_bindings(src, name).is_ok());
        if let Some((key, src)) = source {
            let option = if catalog.config.sources.len() > 1 {
                format!(" --source {key}")
            } else {
                String::new()
            };
            let item = if crate::app::sources::Adapter::get(&src.adapter)?
                .protected()
                .is_some()
            {
                "SPEC"
            } else {
                "KEY"
            };
            entry["example"] = json!(format!(
                "autopilot add{option} {item} --workflow {name} --dry-run"
            ));
        } else {
            entry["example"] = json!(format!("autopilot add --workflow {name}{input} --dry-run"));
        }
        entry["template"] = json!(tr!(
            locale,
            "Check the assignment, the inputs and the links in the queue plan."
        ));
        return Ok(entry);
    }
    let separator = if name.starts_with('-') { "=" } else { " " };
    entry["example"] = json!(format!("autopilot plan --workflow{separator}{name}{input}"));

    Ok(entry)
}

fn checks(locale: &Locale) -> String {
    let subject = r#"inputs.subject = { from = "source.port" }"#;
    let issues = r#"inputs.issues = { rejections = ["review", "facts"] }"#;
    [
        tr!(
            locale,
            "check = true checks {subject}. With outputs.accepted = false the author gets message and repairs the version within maxRepairs. The group checks it again.",
            subject
        ),
        tr!(
            locale,
            "For a comparison add an array port. {issues} collects the earlier refusals of these checks of the same output. With {when} an empty list gives skipped without a verdict or outputs. See ap get examples report.",
            issues,
            when = r#"when = { nonEmpty = "issues" }"#
        ),
    ]
    .join("\n")
}

fn continuation(locale: &Locale) -> String {
    [
        tr!(
            locale,
            "Fragments of a request (for an agent inside request, inputs in request.inputs)"
        ),
        tr!(
            locale,
            "First turn  {json}",
            json = r#"{"inputs":{"topic":"Topic"}}"#
        ),
        tr!(
            locale,
            "Answer to blocked  {json}",
            json = r#"{"requestId":"Q1","answer":"With an example"}"#
        ),
        tr!(
            locale,
            "Repair  {json}",
            json = r#"{"repair":[{"attemptId":"1:write:1","output":"draft","nodeId":"review","message":"Add an example"}],"previousOutputs":{"draft":{"revision":4,"value":"copy.txt"}}}"#
        ),
        tr!(
            locale,
            "previousOutputs.draft.value is the path to a copy of the artifact. The full protocol is in ap get run --json."
        ),
    ]
    .join("\n")
}

fn kind(op: &Operation) -> &'static str {
    match op {
        Operation::Command { .. } => "command",
        Operation::External { .. } => "external",
        Operation::Agent { .. } => "agent",
        Operation::Approval => "approval",
        Operation::Local => "local",
        Operation::Workflow { .. } => "workflow",
    }
}

pub(crate) fn agents(
    locale: &Locale,
    project: &Project,
    name: Option<&str>,
    machine: bool,
) -> Result<Value, Message> {
    let card = |name: &str| {
        let agent = &project.agents[name];
        if machine {
            let mut entry = json!(agent);
            entry["name"] = json!(name);
            entry
        } else {
            json!(super::observation::agent_details(
                name,
                &agent.executor,
                &agent.settings
            ))
        }
    };
    if let Some(name) = name {
        if !project.agents.contains_key(name) {
            return Err(msg!(
                "Unknown agent {name}. Available agents {agents}. See ap get agents",
                name,
                agents = format!("{:?}", project.agents.keys())
            ));
        }
        return Ok(card(name));
    }
    if !machine && project.agents.is_empty() {
        return Ok(json!(tr!(locale, "The catalogue is empty.")));
    }
    Ok(Value::Array(
        project.agents.keys().map(|name| card(name)).collect(),
    ))
}

fn operations(
    locale: &Locale,
    catalog: &Catalog,
    name: Option<&str>,
    machine: bool,
) -> Result<Value, Message> {
    let Some(uses) = name else {
        return Ok(Value::Array(catalog.definitions.iter().map(|(uses,def)|{
            let mut item = json!({"uses":uses,"description":def.description,"kind":kind(&def.operation)});
            if def.operation.reusable() {
                item["reuse"] = json!(true);
            }
            if let Some(pkg) = &def.package {
                item["package"] = json!(pkg);
            }
            item
        }).collect()));
    };

    let def = catalog.definitions.get(uses).ok_or_else(|| {
        format!("unknown operation or version {uses}. See autopilot get operations")
    })?;
    let mut entry = json!({"uses":uses,"kind":kind(&def.operation),"inputs":def.contract.inputs,
        "outputs":def.contract.outputs,"example":node(locale,uses,&def.contract.inputs)});

    if let Some(pkg) = &def.package {
        entry["package"] = json!(crate::app::PackageBinding::new(
            pkg.clone(),
            &catalog.packages[pkg]
        ));
    }

    if let Some(desc) = described(locale, &def.description) {
        entry["description"] = json!(desc);
    }

    entry["usage"] = json!(tr!(
        locale,
        "All ports are required. Links and limits are in ap plan --workflow NAME, or in ap plan for a queue."
    ));
    if def.operation.reusable() {
        entry["reuse"] = json!(true);
        entry["usage"] = json!(tr!(
            locale,
            "reuse = true allows skipping this call for identical declared inputs. Marking a side effect can skip a required action. Use reuse = false in a new run to force computation."
        ));
    } else if def.can_check() {
        entry["checks"] = json!(checks(locale));
    }

    if matches!(
        def.operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        entry["continuation"] = json!(continuation(locale));
        entry["response"] = json!(if matches!(def.operation, Operation::External { .. }) {
            tr!(
                locale,
                "One JSON on stdout and code 0. On completed return all outputs, on blocked or failed only status and message."
            )
        } else {
            tr!(
                locale,
                "In response return status, message and, on completed, all outputs."
            )
        });
    }

    if def.role.is_some() {
        let node = catalog.graphs["git-delivery"]
            .source
            .nodes
            .iter()
            .find(|n| n.uses == uses)
            .unwrap();
        let bindings = format!(
            "[[nodes]]\n{}",
            toml::to_string(node).map_err(|e| e.to_string())?
        );
        entry["permissions"] = json!(described(locale, &def.description));
        let usage = tr!(
            locale,
            "example is a node from git-delivery. For your own queue see the links, outputs and return limits in ap plan."
        );
        entry["usage"] = json!(if uses == "git.deliver@1" {
            let way = tr!(
                locale,
                "Take inputs.candidate from candidate.commit to join the series. In a graph without git.candidate@1 take it from verify.commit, then the job delivers an independent commit from the queue base."
            );
            format!("{usage} {way}")
        } else {
            usage
        });
        entry["example"] = json!(bindings);
        return Ok(entry);
    }
    if let Some(argv) = def.operation.argv() {
        entry["executor"] = json!(argv[0]);
        entry["permissions"] = json!(tr!(
            locale,
            "A fixed argv in the assigned working directory with the rights of the current user. All declared ports are required."
        ));
    } else if matches!(def.operation, Operation::Approval) {
        entry["example"] = json!(format!(
            "[[nodes]]\nid='approve'\nuses='{uses}'\ninputs.subject={{from='write.draft'}}\ninputs.question={{value='Allow the export?'}}"
        ));
        entry["permissions"] = json!(tr!(
            locale,
            "The owner approves a particular version. subject keeps its original type."
        ));
    } else if let Operation::Agent {
        agent,
        executor,
        settings,
        ..
    } = &def.operation
    {
        entry["agent"] = json!(agent);
        if machine || agent != executor {
            entry["executor"] = json!(executor);
        }
        if let Some(model) = &settings.model {
            entry["model"] = json!(model);
        }
        if let Some(effort) = &settings.effort {
            entry["effort"] = json!(effort);
        }
        if let Some(args) = &settings.args {
            entry["args"] = if machine {
                json!(args)
            } else {
                json!(super::observation::agent_args(args))
            };
        }
        entry["permissions"] = json!(tr!(
            locale,
            "The agent selects a declaration in [agents]. Its executor chooses the adapter and program. A separate session in the assigned working directory with the rights of the current user. An ordinary agent gets an instruction or a skill from the project."
        ));
    } else if let Operation::Workflow { workflow } = &def.operation {
        entry["workflow"] = json!(workflow);
        entry["permissions"] = json!(tr!(
            locale,
            "Only the actions of the nested graph. The outputs are available after it succeeds."
        ));
    }

    Ok(entry)
}
