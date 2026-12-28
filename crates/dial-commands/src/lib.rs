//! Headless command registry shared by slash completion, the action palette, `/help`, RPC
//! discovery (`get_available_commands`), `dial-client`, and `@kiidxatlas/dial-protocol` codegen.
//!
//! Zero `ratatui` or `crossterm` dependencies live here.

use dial_protocol::{
    CommandAliasDescriptor, CommandAvailability, CommandCategoryInfo, CommandDescriptor,
    CommandDuringTurn,
};

/// Commands offered in the everyday menu and palette. Every starter list below is a subset.
/// One command leads each area (`/activity` opens workers, processes and the queue); the ones it
/// covers stay searchable and keep working.
pub const EVERYDAY: &[&str] = &[
    "model",
    "providers",
    "settings",
    "sessions",
    "new",
    "share",
    "plan",
    "goal",
    "activity",
    "review",
    "changes",
    "undo",
    "permissions",
    "memory",
    "extensions",
    "cost",
    "compact",
    "theme",
    "setup",
    "help",
    "exit",
];

/// Leading slash-menu entries when `/` is typed alone, in order.
pub const START_HERE: &[&str] = &[
    "help",
    "model",
    "settings",
    "providers",
    "extensions",
    "setup",
    "sessions",
    "activity",
    "goal",
    "compact",
    "review",
    "changes",
    "undo",
    "memory",
    "cost",
    "theme",
];

/// Palette entries that lead the unfiltered All list, in order.
pub const STARTERS: &[&str] = &[
    "model",
    "providers",
    "settings",
    "help",
    "goal",
    "setup",
    "compact",
    "theme",
];

pub fn everyday(name: &str) -> bool {
    EVERYDAY.contains(&name)
}

/// Expert workflows stay callable; clients decide where to offer explicit discovery.
pub fn expert_workflow(name: &str) -> bool {
    command_spec(name).is_some_and(|spec| spec.expert_workflow)
}

/// Where a command lives in `/help` and the action palette. The order of [`Category::ALL`] is the
/// order sections appear in; advanced categories are collapsed by default but stay searchable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Session,
    Model,
    Review,
    Work,
    Modes,
    Context,
    Integrations,
    Settings,
    Maintenance,
    Learning,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Session,
        Category::Model,
        Category::Review,
        Category::Work,
        Category::Modes,
        Category::Context,
        Category::Integrations,
        Category::Settings,
        Category::Maintenance,
        Category::Learning,
    ];

    /// Stable machine identifier used across RPC and TypeScript clients.
    pub const fn id(self) -> &'static str {
        match self {
            Category::Session => "session",
            Category::Model => "model",
            Category::Review => "review",
            Category::Work => "work",
            Category::Modes => "modes",
            Category::Context => "context",
            Category::Integrations => "integrations",
            Category::Settings => "settings",
            Category::Maintenance => "maintenance",
            Category::Learning => "learning",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Category::Session => "Sessions",
            Category::Model => "Models",
            Category::Review => "Changes & review",
            Category::Work => "Tasks & workers",
            Category::Modes => "Modes",
            Category::Context => "Context & memory",
            Category::Integrations => "Integrations",
            Category::Settings => "Settings & setup",
            Category::Maintenance => "Maintenance",
            Category::Learning => "Learning",
        }
    }

    /// Short label for the palette's tab bar, where every tab must fit one row.
    pub fn tab(self) -> &'static str {
        match self {
            Category::Session => "Sessions",
            Category::Model => "Models",
            Category::Review => "Changes",
            Category::Work => "Tasks",
            Category::Modes => "Modes",
            Category::Context => "Context",
            Category::Integrations => "Tools",
            Category::Settings => "Settings",
            Category::Maintenance => "Upkeep",
            Category::Learning => "Learn",
        }
    }

    /// One line on what the section is for, shown under its heading in `/help`.
    pub fn blurb(self) -> &'static str {
        match self {
            Category::Session => "start, find, branch and share conversations",
            Category::Model => "pick models, providers and how hard they think",
            Category::Review => "see, review, commit or undo what changed",
            Category::Work => "plans, goals, background work and subagents",
            Category::Modes => "change how the agent works for a while",
            Category::Context => "what the agent knows, from memory and skills to added folders",
            Category::Integrations => "extensions, MCP servers, git, SSH and collaboration",
            Category::Settings => "appearance, keys, permissions and first-time setup",
            Category::Maintenance => "storage, updates, benchmarks and schedules",
            Category::Learning => "self-improvement, reliability and decision services",
        }
    }

    /// Collapsed in the default `/help` and the unfiltered palette; `/help all` shows them.
    pub fn advanced(self) -> bool {
        matches!(self, Category::Maintenance | Category::Learning)
    }

    pub fn info(self) -> CommandCategoryInfo {
        CommandCategoryInfo {
            id: self.id().to_owned(),
            title: self.title().to_owned(),
            tab: self.tab().to_owned(),
            blurb: self.blurb().to_owned(),
            advanced: self.advanced(),
        }
    }
}

mod commands;
pub use commands::{
    ArgumentPolicy, Availability, AvailabilityContext, COMMANDS, CommandAlias, CommandSpec,
    DuringTurn, LiveForm, Surface, busy_effect, command_spec, unavailable_reason,
};

/// Category lookup is a thin projection of the shared command table.
pub fn category(name: &str) -> Category {
    command_spec(name).map_or(Category::Settings, |spec| {
        spec.aliases
            .iter()
            .find(|alias| alias.name == name)
            .map_or(spec.category, |alias| alias.category)
    })
}

/// Every command category in canonical display order, ready for wire/codegen export.
pub fn category_infos() -> Vec<CommandCategoryInfo> {
    Category::ALL.into_iter().map(Category::info).collect()
}

/// Projects one static [`CommandSpec`] into a serializable [`CommandDescriptor`].
pub fn descriptor(spec: &CommandSpec) -> CommandDescriptor {
    CommandDescriptor {
        name: spec.name.to_owned(),
        usage: spec.usage.to_owned(),
        description: spec.description.to_owned(),
        category: spec.category.id().to_owned(),
        aliases: spec
            .aliases
            .iter()
            .map(|alias| CommandAliasDescriptor {
                name: alias.name.to_owned(),
                category: alias.category.id().to_owned(),
            })
            .collect(),
        during_turn: match spec.during_turn {
            DuringTurn::Now => CommandDuringTurn::Now,
            DuringTurn::Stop => CommandDuringTurn::Stop,
            DuringTurn::AfterTurn => CommandDuringTurn::AfterTurn,
            DuringTurn::Unavailable => CommandDuringTurn::Unavailable,
        },
        availability: match spec.availability {
            Availability::Always => CommandAvailability::Always,
            Availability::NeedsGit => CommandAvailability::NeedsGit,
            Availability::NeedsIdle => CommandAvailability::NeedsIdle,
            Availability::NeedsSession => CommandAvailability::NeedsSession,
        },
        visible: spec.visible,
        everyday: everyday(spec.name),
        expert_workflow: spec.expert_workflow,
        cli: spec.cli.map(str::to_owned),
        subcommands: spec.subcommands.iter().map(|s| (*s).to_owned()).collect(),
        note: spec.note.map(str::to_owned),
    }
}

/// Every registered command projected into serializable [`CommandDescriptor`]s.
pub fn descriptors() -> Vec<CommandDescriptor> {
    COMMANDS.iter().map(descriptor).collect()
}

#[cfg(test)]
mod category_tests;

#[cfg(test)]
mod starter_tests;
