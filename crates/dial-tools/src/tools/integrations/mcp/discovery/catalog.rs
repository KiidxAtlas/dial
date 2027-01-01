//! One install shape for every MCP listing: the built-in curated list, the official MCP Registry,
//! Smithery, npm and GitHub. Discovery only reads listings. Nothing here starts a server or writes
//! config; callers (the `/extensions` browser and the `mcp_servers` agent tool) run the health
//! check and save the returned [`Change`](crate::config::settings_store::Change) themselves,
//! after approval.
//!
//! Secrets are never invented: a server's required environment variables come back as [`Input`]s
//! that the user must fill in, and a remote that needs a header this module cannot supply is
//! [`Install::Blocked`] with the reason.
use super::{github, npm, registry, smithery};
use crate::config::types::{Config, McpServerConfig};
use anyhow::{Result, anyhow, bail};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// How a curated server is pointed at the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectRoot {
    /// The server does not use the project.
    Unused,
    /// The project root is appended as the last argument (filesystem and git servers).
    LastArg,
    /// The server runs with the project root as its working directory and finds its own files
    /// there (Graphify reads `graphify-out/graph.json`). The entry saves `cwd = "."`, which the
    /// client resolves against the project Dial opened, so one entry serves every project.
    WorkingDir,
}

/// How a curated server is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// A local program. `runtime` must be on PATH and is the program that runs the server.
    Stdio {
        runtime: &'static str,
        args: &'static [&'static str],
    },
    /// A hosted streamable-HTTP endpoint operated by the service itself. Every remote entry
    /// advertises OAuth with dynamic client registration and PKCE S256, so the user only signs
    /// in through the browser; no API key or client ID is needed.
    Remote { url: &'static str },
}

/// A built-in MCP server.
pub struct Curated {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub launch: Launch,
    pub project: ProjectRoot,
    /// Tools the server exposes, for the details pane.
    pub tools: &'static str,
    /// Environment variables the server reads: `(name, description, required)`.
    pub env: &'static [(&'static str, &'static str, bool)],
}

/// Curated servers. Package names were checked against the npm and PyPI registries; packages marked
/// archived upstream still install but are no longer maintained.
pub const CURATED: &[Curated] = &[
    // Hosted servers run by each service. Each answered with a Bearer challenge, published
    // protected-resource metadata for its exact URL (Atlassian: none, so its origin), and accepted
    // a dynamic client registration with PKCE S256 when checked on 2026-12-17, so setup is one
    // browser sign-in. Servers that refused registration (Figma, Gong, GitHub, Slack, HubSpot,
    // Box, Asana) or named another resource were left out.
    Curated {
        id: "notion",
        title: "Notion",
        summary: "search, read and edit Notion pages and databases",
        launch: Launch::Remote {
            url: "https://mcp.notion.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search, fetch, create-pages, update-page and more",
        env: &[],
    },
    Curated {
        id: "linear",
        title: "Linear",
        summary: "find, create and update Linear issues, projects and comments",
        launch: Launch::Remote {
            url: "https://mcp.linear.app/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "list_issues, get_issue, create_issue, update_issue and more",
        env: &[],
    },
    Curated {
        id: "atlassian",
        title: "Atlassian",
        summary: "Jira issues and Confluence pages",
        launch: Launch::Remote {
            url: "https://mcp.atlassian.com/v1/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search, getJiraIssue, createJiraIssue, getConfluencePage and more",
        env: &[],
    },
    Curated {
        id: "sentry",
        title: "Sentry",
        summary: "errors, issues and releases from Sentry",
        launch: Launch::Remote {
            url: "https://mcp.sentry.dev/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search_issues, get_issue_details, find_releases and more",
        env: &[],
    },
    Curated {
        id: "stripe",
        title: "Stripe",
        summary: "customers, payments, invoices and Stripe documentation",
        launch: Launch::Remote {
            url: "https://mcp.stripe.com",
        },
        project: ProjectRoot::Unused,
        tools: "list_customers, create_invoice, search_stripe_documentation and more",
        env: &[],
    },
    Curated {
        id: "vercel",
        title: "Vercel",
        summary: "projects, deployments, logs and Vercel documentation",
        launch: Launch::Remote {
            url: "https://mcp.vercel.com",
        },
        project: ProjectRoot::Unused,
        tools: "list_projects, list_deployments, get_deployment_build_logs and more",
        env: &[],
    },
    Curated {
        id: "supabase",
        title: "Supabase",
        summary: "manage Supabase projects, databases and edge functions",
        launch: Launch::Remote {
            url: "https://mcp.supabase.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "list_projects, execute_sql, apply_migration, get_logs and more",
        env: &[],
    },
    Curated {
        id: "neon",
        title: "Neon",
        summary: "manage Neon Postgres projects, branches and queries",
        launch: Launch::Remote {
            url: "https://mcp.neon.tech/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "list_projects, run_sql, create_branch, describe_table_schema and more",
        env: &[],
    },
    Curated {
        id: "netlify",
        title: "Netlify",
        summary: "create, deploy and manage Netlify sites",
        launch: Launch::Remote {
            url: "https://netlify-mcp.netlify.app/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "netlify-deploy-services, netlify-project-services and more",
        env: &[],
    },
    Curated {
        id: "cloudflare",
        title: "Cloudflare",
        summary: "Workers, KV, R2 and D1 resources in your Cloudflare account",
        launch: Launch::Remote {
            url: "https://bindings.mcp.cloudflare.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "workers_list, kv_namespaces_list, r2_buckets_list, d1_databases_list and more",
        env: &[],
    },
    Curated {
        id: "canva",
        title: "Canva",
        summary: "search, create and export Canva designs",
        launch: Launch::Remote {
            url: "https://mcp.canva.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search-designs, generate-design, export-design and more",
        env: &[],
    },
    Curated {
        id: "monday",
        title: "monday.com",
        summary: "boards, items and updates in monday.com",
        launch: Launch::Remote {
            url: "https://mcp.monday.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "get_board_items, create_item, create_update and more",
        env: &[],
    },
    Curated {
        id: "clickup",
        title: "ClickUp",
        summary: "tasks, lists and documents in ClickUp",
        launch: Launch::Remote {
            url: "https://mcp.clickup.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search, get_task, create_task, update_task and more",
        env: &[],
    },
    Curated {
        id: "airtable",
        title: "Airtable",
        summary: "read and update Airtable bases and records",
        launch: Launch::Remote {
            url: "https://mcp.airtable.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "list_bases, list_records, create_record, update_records and more",
        env: &[],
    },
    Curated {
        id: "dropbox",
        title: "Dropbox",
        summary: "search and read files in Dropbox",
        launch: Launch::Remote {
            url: "https://mcp.dropbox.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search, fetch and more",
        env: &[],
    },
    Curated {
        id: "todoist",
        title: "Todoist",
        summary: "tasks, projects and comments in Todoist",
        launch: Launch::Remote {
            url: "https://ai.todoist.net/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "find-tasks, add-tasks, update-tasks, complete-tasks and more",
        env: &[],
    },
    Curated {
        id: "intercom",
        title: "Intercom",
        summary: "conversations and contacts in Intercom",
        launch: Launch::Remote {
            url: "https://mcp.intercom.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "search, fetch, search_conversations, get_contact and more",
        env: &[],
    },
    Curated {
        id: "webflow",
        title: "Webflow",
        summary: "sites, pages and CMS collections in Webflow",
        launch: Launch::Remote {
            url: "https://mcp.webflow.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "sites_list, pages_list, collections_list and more",
        env: &[],
    },
    Curated {
        id: "paypal",
        title: "PayPal",
        summary: "invoices, orders and transactions in PayPal",
        launch: Launch::Remote {
            url: "https://mcp.paypal.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "create_invoice, list_transactions, create_order and more",
        env: &[],
    },
    Curated {
        id: "square",
        title: "Square",
        summary: "payments, orders, catalog and customers in Square",
        launch: Launch::Remote {
            url: "https://mcp.squareup.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "make_api_request, get_service_info and more",
        env: &[],
    },
    Curated {
        id: "posthog",
        title: "PostHog",
        summary: "product analytics, feature flags and experiments in PostHog",
        launch: Launch::Remote {
            url: "https://mcp.posthog.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "insights, feature flags, experiments, errors",
        env: &[],
    },
    Curated {
        id: "amplitude",
        title: "Amplitude",
        summary: "charts, dashboards and user behavior in Amplitude",
        launch: Launch::Remote {
            url: "https://mcp.amplitude.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "charts, dashboards, cohorts, events",
        env: &[],
    },
    Curated {
        id: "mixpanel",
        title: "Mixpanel",
        summary: "query events, funnels and retention in Mixpanel",
        launch: Launch::Remote {
            url: "https://mcp.mixpanel.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "events, funnels, retention, reports",
        env: &[],
    },
    Curated {
        id: "hex",
        title: "Hex",
        summary: "search and run Hex data projects",
        launch: Launch::Remote {
            url: "https://app.hex.tech/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "projects, runs, data questions",
        env: &[],
    },
    Curated {
        id: "grafana",
        title: "Grafana Cloud",
        summary: "dashboards, metrics, logs and alerts in Grafana Cloud",
        launch: Launch::Remote {
            url: "https://mcp.grafana.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "dashboards, queries, alerts, incidents",
        env: &[],
    },
    Curated {
        id: "honeycomb",
        title: "Honeycomb",
        summary: "query traces and events in Honeycomb",
        launch: Launch::Remote {
            url: "https://mcp.honeycomb.io/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "queries, traces, boards, SLOs",
        env: &[],
    },
    Curated {
        id: "incident-io",
        title: "incident.io",
        summary: "incidents, alerts and on-call in incident.io",
        launch: Launch::Remote {
            url: "https://mcp.incident.io/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "incidents, follow-ups, schedules",
        env: &[],
    },
    Curated {
        id: "launchdarkly",
        title: "LaunchDarkly",
        summary: "feature flags and environments in LaunchDarkly",
        launch: Launch::Remote {
            url: "https://mcp.launchdarkly.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "flags, targeting, environments",
        env: &[],
    },
    Curated {
        id: "gitlab",
        title: "GitLab",
        summary: "issues, merge requests and pipelines on GitLab.com",
        launch: Launch::Remote {
            url: "https://gitlab.com/api/v4/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "issues, merge requests, pipelines, search",
        env: &[],
    },
    Curated {
        id: "postman",
        title: "Postman",
        summary: "collections, requests and APIs in Postman",
        launch: Launch::Remote {
            url: "https://mcp.postman.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "collections, environments, APIs",
        env: &[],
    },
    Curated {
        id: "buildkite",
        title: "Buildkite",
        summary: "pipelines, builds and jobs in Buildkite",
        launch: Launch::Remote {
            url: "https://mcp.buildkite.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "pipelines, builds, job logs",
        env: &[],
    },
    Curated {
        id: "railway",
        title: "Railway",
        summary: "projects, services and deployments on Railway",
        launch: Launch::Remote {
            url: "https://mcp.railway.com",
        },
        project: ProjectRoot::Unused,
        tools: "projects, deployments, logs, variables",
        env: &[],
    },
    Curated {
        id: "prisma",
        title: "Prisma Postgres",
        summary: "create and manage Prisma Postgres databases",
        launch: Launch::Remote {
            url: "https://mcp.prisma.io/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "databases, backups, connection strings",
        env: &[],
    },
    Curated {
        id: "sanity",
        title: "Sanity",
        summary: "content, schemas and releases in Sanity",
        launch: Launch::Remote {
            url: "https://mcp.sanity.io",
        },
        project: ProjectRoot::Unused,
        tools: "documents, queries, schemas, releases",
        env: &[],
    },
    Curated {
        id: "jam",
        title: "Jam",
        summary: "bug reports with console logs, network and replays from Jam",
        launch: Launch::Remote {
            url: "https://mcp.jam.dev/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "jams, logs, network requests",
        env: &[],
    },
    Curated {
        id: "apify",
        title: "Apify",
        summary: "run Apify scrapers and actors and read their results",
        launch: Launch::Remote {
            url: "https://mcp.apify.com",
        },
        project: ProjectRoot::Unused,
        tools: "actors, runs, datasets",
        env: &[],
    },
    Curated {
        id: "miro",
        title: "Miro",
        summary: "read and create content on Miro boards",
        launch: Launch::Remote {
            url: "https://mcp.miro.com/",
        },
        project: ProjectRoot::Unused,
        tools: "boards, diagrams, sticky notes",
        env: &[],
    },
    Curated {
        id: "framer",
        title: "Framer",
        summary: "pages, components and CMS in Framer",
        launch: Launch::Remote {
            url: "https://mcp.framer.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "pages, CMS collections, components",
        env: &[],
    },
    Curated {
        id: "wix",
        title: "Wix",
        summary: "sites, stores, bookings and content in Wix",
        launch: Launch::Remote {
            url: "https://mcp.wix.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "sites, products, orders, bookings",
        env: &[],
    },
    Curated {
        id: "coda",
        title: "Coda",
        summary: "docs, tables and pages in Coda",
        launch: Launch::Remote {
            url: "https://coda.io/apis/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "docs, tables, rows, pages",
        env: &[],
    },
    Curated {
        id: "granola",
        title: "Granola",
        summary: "meeting notes and transcripts from Granola",
        launch: Launch::Remote {
            url: "https://mcp.granola.ai/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "meetings, notes, transcripts",
        env: &[],
    },
    Curated {
        id: "fireflies",
        title: "Fireflies",
        summary: "meeting transcripts and summaries from Fireflies",
        launch: Launch::Remote {
            url: "https://api.fireflies.ai/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "transcripts, summaries, action items",
        env: &[],
    },
    Curated {
        id: "cal-com",
        title: "Cal.com",
        summary: "bookings, event types and availability in Cal.com",
        launch: Launch::Remote {
            url: "https://mcp.cal.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "bookings, event types, schedules",
        env: &[],
    },
    Curated {
        id: "egnyte",
        title: "Egnyte",
        summary: "search and read files in Egnyte",
        launch: Launch::Remote {
            url: "https://mcp-server.egnyte.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "files, folders, search",
        env: &[],
    },
    Curated {
        id: "zapier",
        title: "Zapier",
        summary: "actions in thousands of apps, including Gmail, Google Calendar, Sheets, Outlook and Slack, through Zapier",
        launch: Launch::Remote {
            url: "https://mcp.zapier.com/api/mcp/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "the actions you enable in Zapier",
        env: &[],
    },
    Curated {
        id: "make",
        title: "Make",
        summary: "run Make scenarios as tools",
        launch: Launch::Remote {
            url: "https://mcp.make.com",
        },
        project: ProjectRoot::Unused,
        tools: "scenarios you expose",
        env: &[],
    },
    Curated {
        id: "attio",
        title: "Attio",
        summary: "records, lists and notes in the Attio CRM",
        launch: Launch::Remote {
            url: "https://mcp.attio.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "people, companies, deals, notes",
        env: &[],
    },
    Curated {
        id: "close",
        title: "Close",
        summary: "leads, contacts and activities in the Close CRM",
        launch: Launch::Remote {
            url: "https://mcp.close.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "leads, opportunities, activities",
        env: &[],
    },
    Curated {
        id: "klaviyo",
        title: "Klaviyo",
        summary: "campaigns, flows and profiles in Klaviyo",
        launch: Launch::Remote {
            url: "https://mcp.klaviyo.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "campaigns, flows, segments, metrics",
        env: &[],
    },
    Curated {
        id: "mailchimp",
        title: "Mailchimp",
        summary: "audiences, campaigns and reports in Mailchimp",
        launch: Launch::Remote {
            url: "https://mcp.mailchimp.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "audiences, campaigns, reports",
        env: &[],
    },
    Curated {
        id: "mercury",
        title: "Mercury",
        summary: "accounts and transactions in Mercury banking",
        launch: Launch::Remote {
            url: "https://mcp.mercury.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "accounts, transactions, recipients",
        env: &[],
    },
    Curated {
        id: "ramp",
        title: "Ramp",
        summary: "spend, cards and reimbursements in Ramp",
        launch: Launch::Remote {
            url: "https://mcp.ramp.com/mcp",
        },
        project: ProjectRoot::Unused,
        tools: "transactions, cards, bills, reimbursements",
        env: &[],
    },
    Curated {
        id: "polar",
        title: "Polar",
        summary: "products, orders and subscriptions in Polar",
        launch: Launch::Remote {
            url: "https://mcp.polar.sh/mcp/polar-mcp",
        },
        project: ProjectRoot::Unused,
        tools: "products, customers, subscriptions",
        env: &[],
    },
    // Official stdio setup: https://nuxt.com/docs/4.x/guide/ai/mcp
    Curated {
        id: "nuxt",
        title: "Nuxt",
        summary: "official Nuxt documentation, modules, blog posts and deployment guides",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "mcp-remote", "https://nuxt.com/mcp"],
        },
        project: ProjectRoot::Unused,
        tools: "list-documentation-pages, get-documentation-page, list-modules, get-module and more",
        env: &[],
    },
    Curated {
        id: "memory",
        title: "Memory",
        summary: "persistent knowledge graph across sessions",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-memory"],
        },
        project: ProjectRoot::Unused,
        tools: "create_entities, create_relations, search_nodes, read_graph",
        env: &[],
    },
    Curated {
        id: "filesystem",
        title: "Filesystem",
        summary: "read and write files under the project root",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-filesystem"],
        },
        project: ProjectRoot::LastArg,
        tools: "read_file, write_file, list_directory, search_files",
        env: &[],
    },
    Curated {
        id: "sequential-thinking",
        title: "Sequential thinking",
        summary: "structured step-by-step reasoning tool",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-sequential-thinking"],
        },
        project: ProjectRoot::Unused,
        tools: "sequentialthinking",
        env: &[],
    },
    Curated {
        id: "fetch",
        title: "Fetch",
        summary: "download web pages as markdown",
        launch: Launch::Stdio {
            runtime: "uvx",
            args: &["mcp-server-fetch"],
        },
        project: ProjectRoot::Unused,
        tools: "fetch",
        env: &[],
    },
    Curated {
        id: "time",
        title: "Time",
        summary: "current time and timezone conversion",
        launch: Launch::Stdio {
            runtime: "uvx",
            args: &["mcp-server-time"],
        },
        project: ProjectRoot::Unused,
        tools: "get_current_time, convert_time",
        env: &[],
    },
    Curated {
        id: "everything",
        title: "Everything",
        summary: "reference server that exercises every MCP feature (for testing Dial)",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-everything"],
        },
        project: ProjectRoot::Unused,
        tools: "echo, add, longRunningOperation, getTinyImage and more",
        env: &[],
    },
    Curated {
        id: "git",
        title: "Git",
        summary: "read history, diffs and status of the project's git repository",
        launch: Launch::Stdio {
            runtime: "uvx",
            args: &["mcp-server-git", "--repository"],
        },
        project: ProjectRoot::LastArg,
        tools: "git_status, git_diff, git_log, git_add, git_commit and more",
        env: &[],
    },
    // Local stdio server from the graphifyy PyPI package (`mcp` extra):
    // https://github.com/Graphify-Labs/graphify. It starts without a graph and loads
    // graphify-out/graph.json (or $GRAPHIFY_OUT) from its working directory on each call.
    Curated {
        id: "graphify",
        title: "Graphify",
        summary: "query a local code knowledge graph (build it first: graphify extract . --code-only)",
        launch: Launch::Stdio {
            runtime: "uvx",
            args: &["--from", "graphifyy[mcp]", "graphify-mcp"],
        },
        project: ProjectRoot::WorkingDir,
        tools: "query_graph, get_node, get_neighbors, shortest_path, god_nodes and more",
        env: &[],
    },
    Curated {
        id: "playwright",
        title: "Playwright",
        summary: "drive a real browser: navigate, click, type and screenshot",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@playwright/mcp@latest"],
        },
        project: ProjectRoot::Unused,
        tools: "browser_navigate, browser_click, browser_snapshot, browser_take_screenshot",
        env: &[],
    },
    Curated {
        id: "context7",
        title: "Context7",
        summary: "current library documentation and code examples",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@upstash/context7-mcp"],
        },
        project: ProjectRoot::Unused,
        tools: "resolve-library-id, get-library-docs",
        env: &[],
    },
    Curated {
        id: "puppeteer",
        title: "Puppeteer",
        summary: "headless Chrome: navigate, screenshot and run scripts (archived upstream)",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-puppeteer"],
        },
        project: ProjectRoot::Unused,
        tools: "puppeteer_navigate, puppeteer_screenshot, puppeteer_click, puppeteer_evaluate",
        env: &[],
    },
    Curated {
        id: "github",
        title: "GitHub",
        summary: "issues, pull requests, files and code search (needs a token)",
        launch: Launch::Stdio {
            runtime: "docker",
            args: &[
                "run",
                "-i",
                "--rm",
                "-e",
                "GITHUB_PERSONAL_ACCESS_TOKEN",
                "ghcr.io/github/github-mcp-server",
            ],
        },
        project: ProjectRoot::Unused,
        tools: "search_code, issue_read, create_pull_request, get_file_contents and more",
        env: &[(
            "GITHUB_PERSONAL_ACCESS_TOKEN",
            "GitHub personal access token",
            true,
        )],
    },
    Curated {
        id: "brave-search",
        title: "Brave search",
        summary: "web and local search through the Brave Search API (needs a key; archived upstream)",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-brave-search"],
        },
        project: ProjectRoot::Unused,
        tools: "brave_web_search, brave_local_search",
        env: &[("BRAVE_API_KEY", "Brave Search API key", true)],
    },
    Curated {
        id: "slack",
        title: "Slack",
        summary: "read channels and post messages (needs a bot token; archived upstream)",
        launch: Launch::Stdio {
            runtime: "npx",
            args: &["-y", "@modelcontextprotocol/server-slack"],
        },
        project: ProjectRoot::Unused,
        tools: "slack_list_channels, slack_post_message, slack_get_channel_history",
        env: &[
            ("SLACK_BOT_TOKEN", "Slack bot token (xoxb-...)", true),
            ("SLACK_TEAM_ID", "Slack workspace ID", true),
        ],
    },
];

/// Where listings are read from. Tests point them at a loopback fixture.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub official: String,
    pub smithery: String,
    pub npm: String,
    pub pypi: String,
    pub github_api: String,
    pub github_raw: String,
}

impl Endpoints {
    pub fn live() -> Self {
        Self {
            official: registry::OFFICIAL_URL.to_owned(),
            smithery: smithery::registry_url(),
            npm: npm::URL.to_owned(),
            pypi: "https://pypi.org/pypi".to_owned(),
            github_api: github::API_URL.to_owned(),
            github_raw: github::RAW_URL.to_owned(),
        }
    }

    /// Every listing on one base URL, for tests that serve them all from one fixture.
    pub fn at(base: &str) -> Self {
        Self {
            official: base.to_owned(),
            smithery: base.to_owned(),
            npm: base.to_owned(),
            pypi: base.to_owned(),
            github_api: base.to_owned(),
            github_raw: base.to_owned(),
        }
    }
}

/// Where a candidate was listed. The first source of a merged candidate decides how it installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Official,
    Smithery,
    Npm,
    Github,
    Curated,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Official => "official",
            Source::Smithery => "smithery",
            Source::Npm => "npm",
            Source::Github => "github",
            Source::Curated => "curated",
        }
    }
}

/// An environment variable or setting the user must supply before the server can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub key: String,
    pub description: String,
    pub required: bool,
    /// Shown masked while typing.
    pub secret: bool,
}

/// How a candidate runs, decided from its listing alone.
#[derive(Clone, Debug)]
pub enum Install {
    /// A stdio program or a remote URL. Required inputs are filled in as environment entries.
    Server(Box<McpServerConfig>),
    /// Decided by [`resolve`] when installing, from details the listing does not carry. The text
    /// says what is looked up.
    Deferred(String),
    /// Cannot be installed from here. The reason is shown to the user.
    Blocked(String),
}

/// One server from any listing, in the shape every browser and tool uses.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// Listing name: registry name, curated id, Smithery qualified name, `npm:<package>` or
    /// `github:<owner>/<repo>`.
    pub name: String,
    pub title: String,
    pub description: String,
    /// Listings that returned this server, first one first.
    pub sources: Vec<Source>,
    /// Extra badges such as `verified`.
    pub badges: Vec<String>,
    pub install: Install,
    pub inputs: Vec<Input>,
    /// Source repository URL, when the listing names one.
    pub repository: Option<String>,
}

impl Candidate {
    pub fn origin(&self) -> Source {
        self.sources.first().copied().unwrap_or(Source::Official)
    }

    /// Whether installing can be attempted: a ready install or one [`resolve`] decides.
    pub fn installable(&self) -> bool {
        matches!(self.install, Install::Server(_) | Install::Deferred(_))
    }

    /// The first required input with no value in `values` (blank counts as missing).
    pub fn missing_required(&self, values: &BTreeMap<String, String>) -> Option<&Input> {
        self.inputs.iter().find(|input| {
            input.required
                && values
                    .get(&input.key)
                    .is_none_or(|value| value.trim().is_empty())
        })
    }

    /// The server config to save: the install with each non-blank supplied value as an env entry.
    pub fn server(&self, values: &BTreeMap<String, String>) -> Result<McpServerConfig> {
        let mut server = match &self.install {
            Install::Server(server) => (**server).clone(),
            Install::Deferred(_) => bail!("`{}` must be resolved before it installs", self.name),
            Install::Blocked(reason) => bail!("{reason}"),
        };
        if let Some(input) = self.missing_required(values) {
            bail!(
                "`{}` is required before `{}` can start",
                input.key,
                self.name
            );
        }
        for input in &self.inputs {
            if let Some(value) = values
                .get(&input.key)
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            {
                server.env.insert(input.key.clone(), value.to_owned());
            }
        }
        Ok(server)
    }

    /// One line for the details pane and the agent: the command or URL, or why it is blocked.
    pub fn install_summary(&self) -> String {
        match &self.install {
            Install::Server(server) => command_line(server),
            Install::Deferred(lookup) => format!("decided when installing: {lookup}"),
            Install::Blocked(reason) => format!("not installable here: {reason}"),
        }
    }
}

/// `program arg arg`, or the URL of a remote server.
pub fn command_line(server: &McpServerConfig) -> String {
    match &server.url {
        Some(url) => url.clone(),
        None => std::iter::once(server.program.display().to_string())
            .chain(server.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Whether a setting name holds a credential, so its value is masked and never echoed.
pub fn looks_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "openapi_mcp_headers"
        || key == "authorization"
        || ["key", "token", "secret", "password"]
            .iter()
            .any(|word| key.contains(word))
}

/// `<user_dir>/mcp`, where package caches are redirected so nothing lands in a global cache.
pub fn mcp_cache_dir(user_dir: &Path) -> PathBuf {
    crate::config::paths::mcp_dir(user_dir)
}

/// Environment that keeps npm and uv caches under Dial's user directory.
pub fn cache_env(user_dir: &Path) -> BTreeMap<String, String> {
    let cache = mcp_cache_dir(user_dir);
    BTreeMap::from([
        (
            "npm_config_cache".to_string(),
            cache.join("npm").display().to_string(),
        ),
        (
            "UV_CACHE_DIR".to_string(),
            cache.join("uv").display().to_string(),
        ),
    ])
}

/// The config table name for a listing name: the last path segment, lowercased, with only
/// `[a-z0-9_-]` kept. Dots would make a TOML path nest, so they are never kept.
pub fn config_name(name: &str) -> String {
    let name = name.trim();
    let name = [npm::PREFIX, github::PREFIX]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name);
    let last = name.rsplit('/').next().unwrap_or("");
    let mut out = String::new();
    for c in last.chars().map(|c| c.to_ascii_lowercase()) {
        let c = if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            c
        } else {
            '-'
        };
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "mcp-server".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Finds an executable on PATH or in Dial's managed runtime installs without running it.
/// On Windows a bare name also matches its `PATHEXT` form, so `npx` is found as `npx.cmd`.
pub fn on_path(program: &str) -> bool {
    if Path::new(program).components().count() > 1 {
        return crate::platform::fs::executable_candidate(Path::new(program)).is_some();
    }
    if crate::platform::fs::system_program(program).is_some() {
        return true;
    }
    crate::config::paths::user_dir()
        .ok()
        .and_then(|user_dir| crate::setup::deps::managed_program(&user_dir, program))
        .is_some()
}

/// Why a health check found no tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckFailure {
    /// The server answered HTTP 401 with an OAuth (Bearer) challenge. It is reachable and only
    /// needs `/mcp login <name>`, which requires a config entry, so installers save it anyway.
    SignIn(String),
    /// Anything else: the server did not start, did not answer, or listed no tools.
    Failed(String),
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignIn(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

/// Starts `server` once and counts its tools. `Err` when it lists none or fails to start;
/// [`CheckFailure::SignIn`] when it only lacks an OAuth sign-in. A package OSV.dev reports as
/// malicious is refused before it is started (see [`super::osv`]).
pub fn check(
    config: &Config,
    name: &str,
    server: &McpServerConfig,
) -> std::result::Result<usize, CheckFailure> {
    check_tools(config, name, server).map(|tools| tools.len())
}

/// Return the tool IDs offered during one explicit check, including for disabled entries.
///
/// # Errors
/// Returns the same refusals and connection failures as [`check`].
pub fn check_tools(
    config: &Config,
    name: &str,
    server: &McpServerConfig,
) -> std::result::Result<Vec<String>, CheckFailure> {
    if let Some(why) = super::osv::refusal(super::osv::URL, name, server) {
        return Err(CheckFailure::Failed(why));
    }
    // An explicit health check tests disabled entries without enabling them in saved config.
    let mut server = server.clone();
    server.enabled = true;
    let specs = BTreeMap::from([(name.to_string(), server)]);
    let load = super::connect_extra(&specs, config);
    let tools = load.live.offered_tools();
    if tools.is_empty() {
        let why = load
            .notices
            .first()
            .cloned()
            .unwrap_or_else(|| "the server listed no tools".into());
        return Err(if load.sign_in.iter().any(|signed| signed == name) {
            CheckFailure::SignIn(why)
        } else {
            CheckFailure::Failed(why)
        });
    }
    Ok(tools.iter().map(|tool| tool.name().to_owned()).collect())
}

// ---- Curated ----------------------------------------------------------------------------------

/// The candidate for a curated entry. Its install is ready; required env entries are inputs.
pub fn curated_candidate(item: &Curated, user_dir: &Path, project_root: &Path) -> Candidate {
    let server = match item.launch {
        Launch::Stdio { runtime, args } => {
            let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            if item.project == ProjectRoot::LastArg {
                args.push(project_root.display().to_string());
            }
            McpServerConfig {
                program: PathBuf::from(runtime),
                args,
                env: cache_env(user_dir),
                cwd: (item.project == ProjectRoot::WorkingDir).then(|| PathBuf::from(".")),
                enabled: true,
                ..Default::default()
            }
        }
        Launch::Remote { url } => McpServerConfig {
            url: Some(url.to_owned()),
            enabled: true,
            ..Default::default()
        },
    };
    Candidate {
        name: item.id.to_owned(),
        title: item.title.to_owned(),
        description: item.summary.to_owned(),
        sources: vec![Source::Curated],
        badges: Vec::new(),
        install: Install::Server(Box::new(server)),
        repository: None,
        inputs: item
            .env
            .iter()
            .map(|(key, description, required)| Input {
                key: (*key).to_owned(),
                description: (*description).to_owned(),
                required: *required,
                secret: looks_secret(key),
            })
            .collect(),
    }
}

/// Whether installing this curated entry saves the open project's path in its configuration.
pub fn saves_project_path(id: &str) -> bool {
    CURATED
        .iter()
        .any(|item| item.id == id && item.project == ProjectRoot::LastArg)
}

/// Curated entries whose id, title or summary contains `query` (all of them when empty).
pub fn curated_matches(query: &str, user_dir: &Path, project_root: &Path) -> Vec<Candidate> {
    let needle = query.trim().to_lowercase();
    CURATED
        .iter()
        .filter(|item| {
            needle.is_empty()
                || [item.id, item.title, item.summary]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&needle))
        })
        .map(|item| curated_candidate(item, user_dir, project_root))
        .collect()
}

// ---- Merge ------------------------------------------------------------------------------------

/// Owner-qualified identity used to spot one server listed twice: `owner/name` with any leading `@`
/// and `io.github.` removed, lowercased. Bare curated ids and unscoped npm packages have no owner,
/// so they never match an unrelated listing that happens to end in the same word.
pub fn dedupe_key(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_prefix(github::PREFIX).unwrap_or(name);
    if let Some(package) = name.strip_prefix(npm::PREFIX)
        && !package.starts_with('@')
    {
        return name.to_ascii_lowercase();
    }
    let name = name.strip_prefix(npm::PREFIX).unwrap_or(name);
    name.trim_start_matches('@')
        .trim_start_matches("io.github.")
        .to_ascii_lowercase()
}

/// The package a stdio install runs as a whole (`npx -y <pkg>[@v]`, `npx -y --package=<pkg> <cmd>`,
/// `uvx [--from <pkg>[extras]==v] <cmd>`), so listings that run the same package fold together.
/// Installs with further arguments (a bridge to a URL, a project root) are not a package identity.
fn package_key(server: &McpServerConfig) -> Option<String> {
    let package = launched_package(server).filter(|package| package.whole)?;
    Some(format!(
        "package:{}:{}",
        package.ecosystem.to_ascii_lowercase(),
        package.name.to_ascii_lowercase()
    ))
}

/// The registry package a stdio server is launched from.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::tools::integrations::mcp) struct LaunchedPackage<'a> {
    /// OSV ecosystem name: `npm` or `PyPI`.
    pub ecosystem: &'static str,
    pub name: &'a str,
    /// A pinned release (`1.2.3`); tags such as `latest` are not versions.
    pub version: Option<&'a str>,
    /// The arguments are exactly the launch, with nothing after the package or its command.
    pub whole: bool,
}

/// The package behind `npx -y <pkg>[@v] …`, `npx -y --package=<pkg>[@v] <cmd> …`,
/// `uvx --from <pkg>[extras][==v] <cmd> …` or `uvx <pkg> …`. `None` for anything else.
pub(in crate::tools::integrations::mcp) fn launched_package(
    server: &McpServerConfig,
) -> Option<LaunchedPackage<'_>> {
    let args: Vec<&str> = server.args.iter().map(String::as_str).collect();
    let program = server.program.to_str()?;
    let pinned = |version: &'_ str| {
        version.starts_with(|c: char| c.is_ascii_digit()) && super::fetch::plain_version(version)
    };
    match (program, args.as_slice()) {
        ("npx", ["-y", spec, rest @ ..]) => {
            let (spec, whole) = match spec.strip_prefix("--package=") {
                Some(spec) => (spec, rest.len() == 1),
                None => (*spec, rest.is_empty()),
            };
            let name = unversioned(spec);
            let version = spec[name.len()..].strip_prefix('@').filter(|v| pinned(v));
            Some(LaunchedPackage {
                ecosystem: "npm",
                name,
                version,
                whole,
            })
        }
        // Extras (`graphifyy[mcp]`) select optional dependencies of the same package.
        ("uvx", ["--from", spec, _, rest @ ..]) => Some(LaunchedPackage {
            ecosystem: "PyPI",
            name: spec.split(['=', '[']).next()?,
            version: spec
                .split_once("==")
                .map(|(_, version)| version)
                .filter(|v| pinned(v)),
            whole: rest.is_empty(),
        }),
        ("uvx", [package, rest @ ..]) if !package.starts_with('-') => Some(LaunchedPackage {
            ecosystem: "PyPI",
            name: package,
            version: None,
            whole: rest.is_empty(),
        }),
        _ => None,
    }
}

/// `name@version` or `@scope/name@version` without the version.
fn unversioned(spec: &str) -> &str {
    let start = usize::from(spec.starts_with('@'));
    match spec[start..].find('@') {
        Some(at) => &spec[..start + at],
        None => spec,
    }
}

/// `https://<host>/<owner>/<repo>` for a repository given as a git URL, a page inside the
/// repository, or npm's `github:owner/repo` and `owner/repo` shorthands. `None` when it names no
/// owner and repository.
pub fn normalize_repository(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("git+").unwrap_or(raw);
    let shorthand = raw
        .strip_prefix("github:")
        .or_else(|| (!raw.contains(':')).then_some(raw));
    let url = if let Some(path) = shorthand {
        format!("https://github.com/{path}")
    } else if let Some(path) = raw.strip_prefix("git@") {
        format!("https://{}", path.replacen(':', "/", 1))
    } else {
        raw.replacen("ssh://git@", "https://", 1)
            .replacen("git://", "https://", 1)
    };
    let url = url::Url::parse(&url).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let mut segments = url.path_segments()?.filter(|segment| !segment.is_empty());
    let owner = segments.next()?;
    let repo = segments.next()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (plain(owner) && plain(repo)).then(|| format!("https://{host}/{owner}/{repo}"))
}

/// Folds listings of the same server into one candidate. The first listing keeps its install;
/// later ones add their source (and badges) to it. Listings match on their owner-qualified name
/// or the package their install runs. A GitHub row also matches the one listing that names its
/// repository; a repository named by several listings holds several servers, so it matches none.
pub fn merge(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut repositories: HashMap<String, Option<usize>> = HashMap::new();
    for candidate in candidates {
        let mut keys = vec![dedupe_key(&candidate.name)];
        if let Install::Server(server) = &candidate.install {
            keys.extend(package_key(server));
        }
        let repository = candidate.repository.as_deref().map(str::to_ascii_lowercase);
        let github = candidate.origin() == Source::Github;
        let found = keys
            .iter()
            .find_map(|key| index.get(key).copied())
            .or_else(|| {
                github
                    .then(|| repositories.get(repository.as_deref()?).copied().flatten())
                    .flatten()
            });
        let slot = match found {
            Some(slot) => {
                let existing = &mut out[slot];
                for source in candidate.sources {
                    if !existing.sources.contains(&source) {
                        existing.sources.push(source);
                    }
                }
                for badge in candidate.badges {
                    if !existing.badges.contains(&badge) {
                        existing.badges.push(badge);
                    }
                }
                if existing.repository.is_none() {
                    existing.repository = candidate.repository;
                }
                slot
            }
            None => {
                out.push(candidate);
                out.len() - 1
            }
        };
        for key in keys {
            index.entry(key).or_insert(slot);
        }
        if let Some(repository) = repository
            && !github
        {
            repositories
                .entry(repository)
                .and_modify(|owner| {
                    if *owner != Some(slot) {
                        *owner = None;
                    }
                })
                .or_insert(Some(slot));
        }
    }
    out
}

// ---- Discovery and resolution -----------------------------------------------------------------

/// One page of merged results. A listing that fails only adds a notice; the others still show.
#[derive(Debug, Default)]
pub struct Discovery {
    pub candidates: Vec<Candidate>,
    pub more: bool,
    pub notices: Vec<String>,
}

/// Official registry, Smithery, npm and GitHub, read concurrently and merged in that order, then
/// curated. Curated entries appear on the first page only.
pub fn discover(endpoints: &Endpoints, config: &Config, query: &str, page: usize) -> Discovery {
    let page = page.max(1);
    let query = query.trim();
    let user_dir = &config.user_dir;
    let mut found = Vec::new();
    let mut notices = Vec::new();
    let mut more = false;
    let key = match smithery::resolve_api_key(user_dir) {
        Ok(key) => key,
        Err(error) => {
            notices.push(format!("Smithery key: {error:#}"));
            None
        }
    };
    let key = key.as_deref();
    let pages = std::thread::scope(|scope| {
        [
            (
                "official registry",
                scope
                    .spawn(|| registry::search_page_at(&endpoints.official, query, page, user_dir)),
            ),
            (
                "Smithery",
                scope.spawn(|| {
                    smithery::browse_page_at(&endpoints.smithery, query, page, key)
                        .map_err(|error| anyhow!(error.message))
                }),
            ),
            (
                "npm",
                scope.spawn(|| npm::search_page_at(&endpoints.npm, query, page, user_dir)),
            ),
            (
                "GitHub",
                scope.spawn(|| github::search_page_at(&endpoints.github_api, query, page)),
            ),
        ]
        .map(|(label, handle)| {
            let result = handle
                .join()
                .unwrap_or_else(|_| Err(anyhow!("the listing request panicked")));
            (label, result)
        })
    });
    for (label, result) in pages {
        match result {
            Ok((rows, next)) => {
                found.extend(rows);
                more |= next;
            }
            Err(error) => notices.push(format!("{label}: {error:#}")),
        }
    }
    if page == 1 {
        found.extend(curated_matches(query, user_dir, &config.project_root));
    }
    let mut candidates = merge(found);
    rank(&mut candidates, query);
    Discovery {
        candidates,
        more,
        notices,
    }
}

/// Moves rows whose name is the query to the top, then rows whose name contains it, keeping
/// each listing's own order within those groups. Loose provider matches (Smithery matches
/// descriptions) would otherwise push an exact npm or GitHub match far down the page.
fn rank(candidates: &mut [Candidate], query: &str) {
    let query = normalized(query);
    if query.is_empty() {
        return;
    }
    candidates.sort_by_key(|candidate| {
        let names = [normalized(&candidate.title), config_name(&candidate.name)];
        if names.contains(&query) {
            0
        } else if names.iter().any(|name| name.contains(&query)) {
            1
        } else {
            2
        }
    });
}

fn normalized(text: &str) -> String {
    text.trim()
        .to_ascii_lowercase()
        .replace(['_', '.', ' '], "-")
}

/// The candidate to install for `id`: a curated id, an `npm:` package, a `github:` repository, or
/// an exact official registry name. Smithery names are not resolved here; they install through
/// their own settings form.
pub fn resolve(endpoints: &Endpoints, config: &Config, id: &str) -> Result<Candidate> {
    let id = id.trim();
    if let Some(package) = id.strip_prefix(npm::PREFIX) {
        return npm::resolve(&endpoints.npm, package, &config.user_dir);
    }
    if let Some(repository) = id.strip_prefix(github::PREFIX) {
        return github::resolve(endpoints, repository, &config.user_dir);
    }
    if let Some(item) = CURATED.iter().find(|item| item.id == id) {
        return Ok(curated_candidate(
            item,
            &config.user_dir,
            &config.project_root,
        ));
    }
    registry::find_at(&endpoints.official, id, &config.user_dir)?.ok_or_else(
        || {
            anyhow!(
                "`{id}` is not in the official MCP registry or the curated list. Search first, then use the exact id of a result."
            )
        },
    )
}

#[cfg(test)]
mod tests;
