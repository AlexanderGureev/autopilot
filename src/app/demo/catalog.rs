pub(crate) struct Example {
    pub name: &'static str,
    pub directory: &'static str,
    pub(super) preview: Option<&'static str>,
    pub files: &'static [(&'static str, &'static str)],
    pub(super) demo: Option<Demo>,
}

#[derive(Clone, Copy)]
pub(crate) struct Repository {
    pub branch: &'static str,
    pub author_name: &'static str,
    pub author_email: &'static str,
    pub message: &'static str,
}

pub(super) struct Demo {
    pub(super) start: Start,
    pub(super) repository: Option<Repository>,
    pub(super) seconds: u32,
    pub(super) tools: &'static [&'static str],
    pub(super) approval: bool,
}

pub(super) enum Start {
    Queue(Inputs, &'static [Add]),
    Direct(&'static [&'static str]),
}

pub(super) enum Inputs {
    Files(&'static str),
    Specs(&'static [(&'static str, &'static str)]),
    Records(&'static str),
}

pub(super) enum Add {
    Keys {
        keys: &'static [&'static str],
        workflow: Option<&'static str>,
        after: Option<&'static str>,
    },
    Remaining(&'static [&'static str]),
    Workflow(&'static str),
}

macro_rules! example {
    ($name:literal, $dir:literal, $preview:tt, $(demo = $demo:expr,)? $($file:literal),+ $(,)?) => {
        Example {
            name: $name,
            demo: example!(@demo $($demo)?),
            directory: $dir,
            preview: example!(@preview $preview),
            files: &[$(($file, include_str!(concat!("../../../", $dir, "/", $file)))),+],
        }
    };
    (@preview direct) => { None };
    (@preview $command:literal) => { Some($command) };
    (@demo $demo:expr) => { Some($demo) };
    (@demo) => { None };
}

pub(crate) const EXAMPLES: &[Example] = &[
    example!(
        "checks",
        "examples/checks",
        "ap plan --workflow checks",
        "autopilot.toml",
        "workflows/checks.toml",
    ),
    example!(
        "feature",
        "examples/feature",
        "ap add 010-json.txt --dry-run",
        demo = Demo {
            start: Start::Queue(
                Inputs::Files("tasks"),
                &[Add::Keys {
                    keys: &["010-json.txt"],
                    workflow: None,
                    after: None,
                }],
            ),
            repository: None,
            seconds: 13,
            tools: &["python3"],
            approval: false,
        },
        "autopilot.toml",
        "bin/agent",
        "tasks/010-json.txt",
        "workflows/feature.toml",
    ),
    example!(
        "developer",
        "examples/developer",
        "ap add --workflow developer --input prompt=Manual --dry-run",
        "autopilot.toml",
        "bin/check",
        "bin/describe",
        "bin/review",
        "prompts/label.txt",
        "spec/actual/010-label.md",
        "workflows/developer.toml",
        "workflows/reviewed.toml",
    ),
    example!(
        "research",
        "examples/research",
        "ap add monday.txt --dry-run",
        "autopilot.toml",
        "bin/analyse",
        "inbox/monday.txt",
        "inbox/tuesday.txt",
        "workflows/research.toml",
    ),
    example!(
        "drawings",
        "examples/drawings",
        "ap add plan.svg --dry-run",
        "autopilot.toml",
        "bin/inventory",
        "inbox/plan.pdf",
        "inbox/plan.svg",
        "inbox/section.pdf",
        "repair/section.pdf",
        "workflows/drawings.toml",
    ),
    example!(
        "documents",
        "examples/documents",
        "ap add --all --dry-run",
        "autopilot.toml",
        "workflows/copy.toml",
        "workflows/summary.toml",
        "bin/summary",
        "bin/prepare",
        "workflows/send.toml",
        "inbox/sample.txt",
    ),
    example!(
        "issues",
        "examples/issues",
        "ap add --all --dry-run",
        demo = Demo {
            approval: false,
            repository: None,
            seconds: 7,
            tools: &["python3"],
            start: Start::Queue(
                Inputs::Records("ready.json"),
                &[
                    Add::Keys {
                        keys: &["Z-101"],
                        workflow: None,
                        after: None,
                    },
                    Add::Keys {
                        keys: &["QA-7"],
                        workflow: None,
                        after: Some("Z-101"),
                    },
                    Add::Remaining(&["A-20", "UI-4", "DOC-3"]),
                ]
            ),
        },
        "autopilot.toml",
        "ready.json",
        "bin/read-issues",
        "bin/write-note",
        "workflows/fix.toml",
    ),
    example!(
        "competitors",
        "examples/competitors",
        direct,
        demo = Demo {
            start: Start::Direct(&["topic=cli"]),
            repository: None,
            seconds: 6,
            tools: &["python3"],
            approval: false,
        },
        "autopilot.toml",
        "workflows/competitors.toml",
        "bin/competitors",
        "offers.csv",
    ),
    example!(
        "newsroom",
        "examples/newsroom",
        direct,
        demo = Demo {
            start: Start::Direct(&[]),
            repository: None,
            seconds: 8,
            tools: &["python3"],
            approval: true,
        },
        "autopilot.toml",
        "opening.json",
        "visits.json",
        "workflows/newsroom.toml",
        "workflows/author.toml",
        "bin/newsroom",
    ),
    example!(
        "invoices",
        "examples/invoices",
        "ap add --all --dry-run",
        demo = Demo {
            start: Start::Queue(
                Inputs::Files("inbox"),
                &[Add::Remaining(&[
                    "INV-101.txt",
                    "INV-102.txt",
                    "INV-103.txt"
                ])]
            ),
            repository: None,
            seconds: 9,
            tools: &["python3"],
            approval: false,
        },
        "autopilot.toml",
        "workflows/invoices.toml",
        "bin/invoices",
        "inbox/INV-101.txt",
        "inbox/INV-102.txt",
        "inbox/INV-103.txt",
    ),
    example!(
        "recovery",
        "examples/recovery",
        "ap add 2.4.txt --dry-run",
        demo = Demo {
            start: Start::Queue(
                Inputs::Files("changes"),
                &[Add::Keys {
                    keys: &["2.4.txt"],
                    workflow: None,
                    after: None,
                }],
            ),
            repository: None,
            seconds: 10,
            tools: &["python3"],
            approval: true,
        },
        "autopilot.toml",
        "workflows/recovery.toml",
        "bin/recovery",
        "changes/2.4.txt",
    ),
    example!(
        "git",
        "examples/git",
        "ap add --all --dry-run",
        demo = Demo {
            start: Start::Queue(
                Inputs::Specs(&[
                    ("010-r4t3s", "spec/actual/010-r4t3s-free-shipping.md"),
                    ("011-r4t3s", "spec/actual/011-r4t3s-out-of-stock.md"),
                ]),
                &[
                    Add::Remaining(&["010-r4t3s", "011-r4t3s"]),
                    Add::Workflow("independent"),
                ]
            ),
            repository: Some(Repository {
                branch: "main",
                author_name: "Autopilot Demo",
                author_email: "demo@example.invalid",
                message: "Initial store project",
            }),
            seconds: 10,
            tools: &["python3", "git"],
            approval: false,
        },
        "autopilot.toml",
        "workflows/git.toml",
        "workflows/independent.toml",
        "workflows/audit.toml",
        "help.txt",
        "store/__init__.py",
        "store/shipping.py",
        "store/stock.py",
        "store/order.py",
        "tests/test_order.py",
        "spec/actual/010-r4t3s-free-shipping.md",
        "spec/actual/011-r4t3s-out-of-stock.md",
        "bin/verify",
        "bin/store",
    ),
    example!(
        "team",
        "examples/team",
        "ap add start.txt --workflow start --dry-run",
        demo = Demo {
            start: Start::Queue(
                Inputs::Files("checks"),
                &[
                    Add::Keys {
                        keys: &["start.txt"],
                        workflow: Some("start"),
                        after: None,
                    },
                    Add::Keys {
                        keys: &["login.txt", "cart.txt"],
                        workflow: None,
                        after: Some("start.txt"),
                    },
                    Add::Keys {
                        keys: &["manual.txt"],
                        workflow: Some("manual"),
                        after: Some("start.txt"),
                    },
                ]
            ),
            repository: None,
            seconds: 9,
            tools: &["python3"],
            approval: true,
        },
        "autopilot.toml",
        "workflows/start.toml",
        "workflows/team.toml",
        "workflows/manual.toml",
        "checks/start.txt",
        "checks/login.txt",
        "checks/cart.txt",
        "checks/manual.txt",
        "checks/urgent.txt",
        "bin/team",
    ),
    example!(
        "report",
        "examples/article",
        "ap plan --workflow report",
        "autopilot.toml",
        "workflows/article.toml",
        "workflows/report-recheck.toml",
        "workflows/report.toml",
        "workflows/submission.toml",
        "bin/export-report",
    ),
    example!(
        "generate",
        "examples/generate",
        "ap add --workflow generate --dry-run",
        ".gitignore",
        "autopilot.toml",
        "workflows/generate.toml",
        "workflows/independent.toml",
        "workflows/review.toml",
        "tools/check",
        "tools/export",
        "tools/generate",
    ),
    example!(
        "analyze",
        "examples/analyze",
        "ap add --workflow analyze --input scope=security --dry-run",
        ".gitignore",
        "autopilot.toml",
        "workflows/analyze.toml",
        "workflows/reports.toml",
        "bin/analyze",
        "bin/prepare",
        "bin/verify",
        "modules/auth.txt",
        "modules/billing.txt",
        "modules/search.txt",
    ),
    example!(
        "implement",
        "examples/implement",
        "ap add SPEC --workflow implement --dry-run",
        "autopilot.toml",
    ),
    example!(
        "publish",
        "examples/specs",
        "ap add 010 --dry-run",
        "autopilot.toml",
        "workflows/publish.toml",
        "workflows/read.toml",
        "bin/label",
        "spec/actual/010-label.md",
    ),
    example!(
        "page",
        "examples/page",
        "ap add 010 --workflow page --dry-run",
        "autopilot.toml",
        "workflows/page.toml",
        "bin/check-page",
        "spec/actual/010-page.md",
    ),
    example!(
        "implement-heavy",
        "examples/development",
        "ap add 009a 010 --workflow implement-heavy --dry-run",
        "autopilot.toml",
        "workflows/implement-heavy.toml",
        "workflows/audit.toml",
        "workflows/report.toml",
        "modules.txt",
        "spec/actual/009a-equipment.md",
        "spec/actual/010-inventory.md",
    ),
    example!(
        "conditions",
        "scenarios",
        "ap plan --workflow conditions",
        "autopilot.toml",
        "workflows/conditions.toml",
        "workflows/review.toml",
        "workflows/pair.toml",
    ),
    example!(
        "packages",
        "examples/packages",
        "ap sync",
        "repos/research/autopilot.toml",
        "repos/research/bin/scan",
        "repos/research/templates/header.txt",
        "repos/research/workflows/scan.toml",
        "repos/format/autopilot.toml",
        "repos/format/bin/wrap",
        "repos/format/templates/frame.txt",
        "repos/format/workflows/wrap.toml",
        "consumer/autopilot.toml",
        "consumer/bin/export",
        "consumer/workflows/brief.toml",
    ),
];
