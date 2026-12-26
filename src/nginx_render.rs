//! Rendering and validated inputs for the bundled nginx configuration.
//! Policy templates are compiled into the binary; deployment data cannot shadow them.
use std::collections::BTreeMap;

use anyhow::{Result, bail, ensure};
use minijinja::{Environment, UndefinedBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{models::NginxObjectKind, nginx};

pub type Settings = Map<String, Value>;
/// Maestro owns settings metadata embedded in generated nginx objects.
pub const SETTINGS_PREFIX: &str = "# maestro-settings: ";

/// Named budgets are shared per client IP across every assignment of that name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitPolicy {
    pub rate: String,
    pub burst: u32,
    pub nodelay: bool,
    pub connections: u32,
}

fn policy_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn validate_limit_references(
    settings: &Settings,
    profiles: &BTreeMap<String, LimitPolicy>,
) -> Result<()> {
    if let Some(name) = settings.get("limit_policy").and_then(Value::as_str) {
        if name != "default" && !profiles.contains_key(name) {
            bail!("unknown limit_policy: {name}");
        }
    }
    for key in ["routes", "children"] {
        if let Some(routes) = settings.get(key).and_then(Value::as_array) {
            for route in routes {
                validate_limit_references(route.as_object().unwrap(), profiles)?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalSettings {
    pub shared: Settings,
    pub site_defaults: Settings,
    pub limit_policies: BTreeMap<String, LimitPolicy>,
    pub allowed_ips: Vec<String>,
    pub free_subdomains: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub listener_profiles: BTreeMap<String, crate::nginx_ingress::ListenerProfile>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub access_policies: BTreeMap<String, crate::nginx_ingress::AccessPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_access: Option<crate::nginx_ingress::HttpAccess>,
}

/// On-disk YAML schema; the HTTP API retains its `shared` field name.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct NginxSettings {
    allowed_ips: Option<Vec<String>>,
    free_subdomains: Option<Vec<String>>,
    global: Settings,
    site_defaults: Settings,
    limit_policies: BTreeMap<String, LimitPolicy>,
    listener_profiles: BTreeMap<String, crate::nginx_ingress::ListenerProfile>,
    access_policies: BTreeMap<String, crate::nginx_ingress::AccessPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_access: Option<crate::nginx_ingress::HttpAccess>,
}

fn encode_global(settings: &GlobalSettings) -> Result<String> {
    Ok(serde_yaml::to_string(&NginxSettings {
        allowed_ips: Some(settings.allowed_ips.clone()),
        free_subdomains: Some(settings.free_subdomains.clone()),
        global: settings.shared.clone(),
        site_defaults: settings.site_defaults.clone(),
        limit_policies: settings.limit_policies.clone(),
        listener_profiles: settings.listener_profiles.clone(),
        access_policies: settings.access_policies.clone(),
        http_access: settings.http_access.clone(),
    })?)
}

const BOOL_SETTINGS: &[&str] = &[
    "enable_lanonly",
    "enable_subfolders",
    "disable_root",
    "enable_large_upload",
    "enable_longlived",
    "enable_streaming",
    "enable_byte_ranges",
    "enable_restricted_sessions",
    "clear_origin",
    "access_log",
    "backend_auth",
    "hide_etag",
    "disable_proxy_redirect",
];
const SIZE_SETTINGS: &[&str] = &["client_max_body_size", "large_upload_max_body_size"];
const TIME_SETTINGS: &[&str] = &[
    "proxy_connect_timeout",
    "proxy_session_timeout",
    "client_upload_timeout",
];

fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-:,= ".contains(&c))
}

fn quantity(value: &Value, suffixes: &str) -> bool {
    let Some(s) = value.as_str() else {
        return false;
    };
    let digits = s.trim_end_matches(|c: char| suffixes.contains(c));
    !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) && s.len() - digits.len() <= 1
}

pub fn validate_site(settings: &Settings) -> Result<()> {
    validate_policy(settings, false, 0)?;
    if let Some(routes) = settings.get("routes").and_then(Value::as_array) {
        let generated = validate_sessions_routes(routes, true)?;
        if settings
            .get("enable_restricted_sessions")
            .and_then(Value::as_bool)
            == Some(true)
        {
            ensure!(
                !generated.iter().any(|path| path.starts_with("/Sessions")),
                "A location's Restricted Sessions conflicts with the site-wide Sessions rule"
            );
        }
    }
    Ok(())
}

// Locations are application-relative even when nested. Carry generated paths
// up the tree so each enclosing location is checked against its competitors.
fn validate_sessions_routes(routes: &[Value], prefix_ancestors: bool) -> Result<Vec<String>> {
    let literal_paths: std::collections::BTreeSet<_> = routes
        .iter()
        .filter_map(|route| {
            match route
                .get("match")
                .and_then(Value::as_str)
                .unwrap_or("prefix")
            {
                "prefix" | "exact" => route["path"].as_str(),
                _ => None,
            }
        })
        .collect();
    let mut generated = Vec::new();
    for route in routes {
        let path = route["path"].as_str().expect("validated route path");
        let prefix = route
            .get("match")
            .and_then(Value::as_str)
            .unwrap_or("prefix")
            == "prefix";
        let mut protected = if let Some(children) = route.get("children").and_then(Value::as_array)
        {
            validate_sessions_routes(children, prefix_ancestors && prefix)?
        } else {
            Vec::new()
        };
        if route
            .get("enable_restricted_sessions")
            .and_then(Value::as_bool)
            == Some(true)
        {
            ensure!(
                prefix_ancestors && prefix,
                "Restricted Sessions requires prefix locations at every enclosing level"
            );
            let sessions = format!("{}/Sessions", path.trim_end_matches('/'));
            if route
                .get("children")
                .and_then(Value::as_array)
                .is_some_and(|children| {
                    children.iter().any(|child| {
                        child["path"]
                            .as_str()
                            .is_some_and(|child_path| child_path.starts_with(&sessions))
                    })
                })
            {
                bail!("Restricted Sessions conflicts with a child location at {sessions}");
            }
            protected.push(sessions);
        }
        for sessions in &protected {
            let longer_conflict = literal_paths
                .range(sessions.as_str()..)
                .next()
                .is_some_and(|candidate| candidate.starts_with(sessions));
            let prefix_conflict = routes.iter().any(|other| {
                let other_path = other["path"].as_str().expect("validated route path");
                other_path.len() > path.len()
                    && sessions.starts_with(other_path)
                    && other
                        .get("match")
                        .and_then(Value::as_str)
                        .unwrap_or("prefix")
                        == "prefix"
            });
            ensure!(
                !longer_conflict && !prefix_conflict,
                "Restricted Sessions conflicts with a competing location at {sessions}"
            );
        }
        generated.extend(protected);
    }
    Ok(generated)
}

fn validate_policy(settings: &Settings, route: bool, depth: usize) -> Result<()> {
    if depth > 8 {
        bail!("route nesting exceeds 8 levels");
    }
    if settings.contains_key("access_policy") && settings.contains_key("enable_lanonly") {
        bail!("choose access_policy or enable_lanonly, not both");
    }
    if route
        && settings.get("access_policy").and_then(Value::as_str) == Some("deny")
        && settings
            .keys()
            .any(|key| !["path", "match", "access_policy"].contains(&key.as_str()))
    {
        bail!("deny routes accept only path, match and access_policy");
    }
    for (key, value) in settings {
        let valid = if BOOL_SETTINGS.contains(&key.as_str()) {
            value.is_boolean()
        } else if SIZE_SETTINGS.contains(&key.as_str()) {
            quantity(value, "kKmMgG")
        } else if TIME_SETTINGS.contains(&key.as_str()) {
            quantity(value, "smhdw")
        } else {
            match key.as_str() {
                "access_policy" => value.as_str().is_some_and(crate::nginx_ingress::name_valid),
                "listener_profile" | "restricted_sessions_policy" if !route => {
                    value.as_str().is_some_and(crate::nginx_ingress::name_valid)
                }
                "limit_policy" => value.as_str().is_some_and(policy_name),
                "proxy_transport" => matches!(value.as_str(), Some("websocket" | "http" | "sse")),
                "cache_policy" => matches!(
                    value.as_str(),
                    Some("inherit" | "no_cache" | "immutable" | "pwa")
                ),
                "x_frame_options" => {
                    matches!(value.as_str(), Some("sameorigin" | "deny" | "upstream"))
                }
                "forwarded_for" => matches!(value.as_str(), Some("replace" | "append")),
                "spa_fallback" | "rewrite_to" => value.as_str().is_some_and(|s| {
                    s.is_empty()
                        || (s.starts_with('/')
                            && token(s)
                            && !s.contains(' ')
                            && !s.contains("//")
                            && !s
                                .split('/')
                                .any(|segment| segment == "." || segment == ".."))
                }),
                "cors_origin" => value.as_str().is_some_and(|s| {
                    s.is_empty()
                        || s == "*"
                        || ((s.starts_with("http://") || s.starts_with("https://"))
                            && token(s)
                            && !s.contains(' '))
                }),
                "routes" if !route => {
                    validate_routes(value, depth + 1)?;
                    true
                }
                "children" if route => {
                    validate_routes(value, depth + 1)?;
                    true
                }
                "path" if route => value.as_str().is_some_and(|s| {
                    s.starts_with('/')
                        && s.len() <= 1024
                        && s.bytes()
                            .all(|c| c.is_ascii_graphic() && !b";{}#\"'".contains(&c))
                }),
                "match" if route => matches!(
                    value.as_str(),
                    Some("prefix" | "exact" | "regex" | "regex_i")
                ),
                "rate_limit" if route => {
                    let obj = value
                        .as_object()
                        .ok_or_else(|| anyhow::anyhow!("rate_limit must be an object"))?;
                    obj.keys().all(|k| k == "zone" || k == "burst")
                        && obj.get("zone").and_then(Value::as_str).is_some_and(|s| {
                            !s.is_empty()
                                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                        })
                        && obj
                            .get("burst")
                            .is_none_or(|v| v.as_u64().is_some_and(|n| n <= 100000))
                }
                _ => false,
            }
        };
        if !valid {
            bail!("invalid nginx setting: {key}");
        }
    }
    Ok(())
}

fn validate_routes(value: &Value, depth: usize) -> Result<()> {
    let routes = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("routes must be an array"))?;
    if routes.len() > 128 {
        bail!("too many routes");
    }
    let mut identities = std::collections::BTreeSet::new();
    for route in routes {
        let route = route
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("route must be an object"))?;
        if !route.contains_key("path") {
            bail!("route path is required");
        }
        validate_policy(route, true, depth)?;
        if !identities.insert((
            route
                .get("match")
                .and_then(Value::as_str)
                .unwrap_or("prefix"),
            route["path"].as_str().unwrap(),
        )) {
            bail!("duplicate route path and match type");
        }
    }
    Ok(())
}

impl GlobalSettings {
    pub fn validate(&self) -> Result<()> {
        validate_site(&self.site_defaults)?;
        if self.limit_policies.len() > 16 {
            bail!("at most 16 limit policies are allowed");
        }
        for (name, policy) in &self.limit_policies {
            let rate = policy
                .rate
                .strip_suffix("r/s")
                .or_else(|| policy.rate.strip_suffix("r/m"));
            if name == "default"
                || !policy_name(name)
                || !rate.is_some_and(|s| {
                    !s.is_empty()
                        && s.bytes().all(|c| c.is_ascii_digit())
                        && s.parse::<u32>().is_ok_and(|n| (1..=100000).contains(&n))
                })
                || policy.burst > 100000
                || !(1..=65535).contains(&policy.connections)
            {
                bail!("invalid limit policy: {name}");
            }
        }
        validate_limit_references(&self.site_defaults, &self.limit_policies)?;
        for (key, value) in &self.shared {
            let valid = match key.as_str() {
                "http_port" | "https_port" => {
                    value.as_u64().is_some_and(|n| (1..=65535).contains(&n))
                }
                "worker_processes" => {
                    value == "auto" || value.as_u64().is_some_and(|n| (1..=1024).contains(&n))
                }
                "worker_connections" => value.as_u64().is_some_and(|n| (1..=1048576).contains(&n)),
                "router_ip" | "resolver_addr" => value
                    .as_str()
                    .is_some_and(|s| s.parse::<std::net::IpAddr>().is_ok()),
                "resolver_validity" => quantity(value, "smhdw"),
                "nginx_daemon" => value.is_boolean(),
                "nginx_user" => value.as_str().is_some_and(|s| {
                    s.is_empty()
                        || s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                }),
                // Accepted only for compatibility with old YAML/API clients; never rendered.
                "default_certificate_dir" => true,
                "var_dir" | "acme_challenge_dir" | "temp_dir" => value
                    .as_str()
                    .is_some_and(|s| s.starts_with('/') && token(s) && !s.contains(' ')),
                "pwa_shell_cache_control" | "pwa_asset_cache_control" => {
                    value.as_str().is_some_and(token)
                }
                _ => false,
            };
            if !valid {
                bail!("invalid shared nginx setting: {key}");
            }
        }
        for ip in &self.allowed_ips {
            ip.parse::<ipnet::IpNet>()
                .or_else(|_| ip.parse::<std::net::IpAddr>().map(ipnet::IpNet::from))?;
        }
        for suffix in &self.free_subdomains {
            nginx::validate_name(suffix, "free subdomain suffix")?;
            if !suffix.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }) {
                bail!("invalid free subdomain suffix");
            }
        }
        crate::nginx_ingress::validate(self)?;
        Ok(())
    }
}

// Only the four Python string methods used by the shipped templates are needed.
// Keeping this callback small avoids the full Python compatibility extension.
fn string_method(
    _state: &mut minijinja::State,
    value: &minijinja::Value,
    method: &str,
    args: &[minijinja::Value],
) -> std::result::Result<minijinja::Value, minijinja::Error> {
    use minijinja::{Error, ErrorKind, value::from_args};
    let s = value
        .as_str()
        .ok_or_else(|| Error::from(ErrorKind::UnknownMethod))?;
    match method {
        "splitlines" => {
            let () = from_args(args)?;
            Ok(s.lines().map(str::to_string).collect::<Vec<_>>().into())
        }
        "split" => {
            let (separator, maxsplit): (Option<String>, Option<usize>) = from_args(args)?;
            let pieces: Vec<String> = match separator {
                Some(separator) if separator.is_empty() => {
                    return Err(Error::new(ErrorKind::InvalidOperation, "empty separator"));
                }
                Some(separator) => s
                    .splitn(
                        maxsplit.map_or(usize::MAX, |n| n.saturating_add(1)),
                        &separator,
                    )
                    .map(str::to_string)
                    .collect(),
                None => s.split_whitespace().map(str::to_string).collect(),
            };
            Ok(pieces.into())
        }
        "endswith" => {
            let (suffix,): (String,) = from_args(args)?;
            Ok(s.ends_with(&suffix).into())
        }
        "rstrip" => {
            let (characters,): (String,) = from_args(args)?;
            Ok(s.trim_end_matches(|c| characters.contains(c))
                .to_string()
                .into())
        }
        _ => Err(Error::from(ErrorKind::UnknownMethod)),
    }
}

pub fn environment(data: &BTreeMap<String, String>) -> Result<Environment<'static>> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_syntax(
        minijinja::syntax::SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .build()?,
    );
    env.set_unknown_method_callback(string_method);
    for &(name, source) in BUNDLE {
        // Only data fragments may override the embedded defaults, never policy code.
        let source = if name.starts_with("settings/") && !name.ends_with(".jinja") {
            data.get(name).map(String::as_str).unwrap_or(source)
        } else {
            source
        };
        env.add_template_owned(name.to_string(), source.to_string())?;
    }
    Ok(env)
}

pub fn site_settings(content: &str) -> Result<Option<Settings>> {
    content
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(SETTINGS_PREFIX))
        .map(serde_json::from_str)
        .transpose()
        .map_err(Into::into)
}

pub fn render_site(
    global: &GlobalSettings,
    settings: &Settings,
    kind: NginxObjectKind,
    domain: &str,
    name: &str,
    server_names: &[String],
) -> Result<String> {
    global.validate()?;
    validate_site(settings)?;
    nginx::validate_name(domain, "domain")?;
    nginx::validate_name(name, "name")?;
    if kind == NginxObjectKind::Subfolder
        && !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        bail!("subfolder must be a literal path segment");
    }
    let mut context = global.shared.clone();
    let normalized = nginx::normalize_server_names(kind, domain, name, server_names)?;
    context.extend(crate::nginx_ingress::context(
        global,
        settings,
        kind,
        &normalized,
    )?);
    validate_limit_references(&context, &global.limit_policies)?;
    context.insert(
        "limit_policies".into(),
        serde_json::to_value(&global.limit_policies)?,
    );
    context.insert("domain".into(), domain.into());
    context.insert("subfolder".into(), name.into());
    context.insert(
        "server_name".into(),
        nginx::normalize_server_names(kind, domain, name, server_names)?
            .join(" ")
            .into(),
    );
    let env = environment(&BTreeMap::new())?;
    let rendered = env
        .get_template(&format!("templates/{}.conf.jinja", kind.as_str()))?
        .render(minijinja::value::Serde(context))?;
    Ok(format!(
        "{SETTINGS_PREFIX}{}\n{rendered}",
        serde_json::to_string(settings)?
    ))
}

// Generated list of versioned inputs. Deployment folders and examples are excluded.
const BUNDLE: &[(&str, &str)] = &[
    (
        "conf.d/00-limit-policies.conf.jinja",
        include_str!("../config/nginx/conf.d/00-limit-policies.conf.jinja"),
    ),
    (
        "net-warden/access-logging.conf.jinja",
        include_str!("../config/nginx/net-warden/access-logging.conf.jinja"),
    ),
    (
        "net-warden/default-drop.conf.jinja",
        include_str!("../config/nginx/net-warden/default-drop.conf.jinja"),
    ),
    (
        "net-warden/http.conf",
        include_str!("../config/nginx/net-warden/http.conf"),
    ),
    (
        "net-warden/log-conditions.conf",
        include_str!("../config/nginx/net-warden/log-conditions.conf"),
    ),
    (
        "net-warden/log-formats.conf",
        include_str!("../config/nginx/net-warden/log-formats.conf"),
    ),
    (
        "net-warden/maps.conf",
        include_str!("../config/nginx/net-warden/maps.conf"),
    ),
    (
        "net-warden/security-trap-gate.conf",
        include_str!("../config/nginx/net-warden/security-trap-gate.conf"),
    ),
    (
        "net-warden/server-guard.conf",
        include_str!("../config/nginx/net-warden/server-guard.conf"),
    ),
    (
        "net-warden/zones.conf",
        include_str!("../config/nginx/net-warden/zones.conf"),
    ),
    (
        "conf.d/00-access-log-map.conf",
        include_str!("../config/nginx/conf.d/00-access-log-map.conf"),
    ),
    (
        "conf.d/00-net-warden.conf",
        include_str!("../config/nginx/conf.d/00-net-warden.conf"),
    ),
    (
        "conf.d/00-pwa-cache-map.conf.jinja",
        include_str!("../config/nginx/conf.d/00-pwa-cache-map.conf.jinja"),
    ),
    (
        "conf.d/00-websocket-map.conf",
        include_str!("../config/nginx/conf.d/00-websocket-map.conf"),
    ),
    (
        "conf.d/01-global.conf.jinja",
        include_str!("../config/nginx/conf.d/01-global.conf.jinja"),
    ),
    (
        "conf.d/02-default-drop.conf",
        include_str!("../config/nginx/conf.d/02-default-drop.conf"),
    ),
    (
        "conf.d/02_domain_upstream_map.conf",
        include_str!("../config/nginx/conf.d/02_domain_upstream_map.conf"),
    ),
    (
        "conf.d/03_subdomain_upstream_map.conf.jinja",
        include_str!("../config/nginx/conf.d/03_subdomain_upstream_map.conf.jinja"),
    ),
    (
        "conf.d/04_subfolder_upstream_map.conf.jinja",
        include_str!("../config/nginx/conf.d/04_subfolder_upstream_map.conf.jinja"),
    ),
    (
        "conf.d/05-http-to-https.conf.jinja",
        include_str!("../config/nginx/conf.d/05-http-to-https.conf.jinja"),
    ),
    (
        "nginx.conf.jinja",
        include_str!("../config/nginx/nginx.conf.jinja"),
    ),
    (
        "resolver.conf.jinja",
        include_str!("../config/nginx/resolver.conf.jinja"),
    ),
    (
        "settings/access_log_suppress.conf",
        include_str!("../config/nginx/settings/access_log_suppress.conf"),
    ),
    (
        "settings/allowed_ips.txt",
        include_str!("../config/nginx/settings/allowed_ips.txt"),
    ),
    (
        "settings/domains.conf",
        include_str!("../config/nginx/settings/domains.conf"),
    ),
    (
        "settings/free_subdomains.txt",
        include_str!("../config/nginx/settings/free_subdomains.txt"),
    ),
    (
        "settings/location.jinja",
        include_str!("../config/nginx/settings/location.jinja"),
    ),
    (
        "settings/proxy.jinja",
        include_str!("../config/nginx/settings/proxy.jinja"),
    ),
    (
        "settings/pwa.jinja",
        include_str!("../config/nginx/settings/pwa.jinja"),
    ),
    (
        "settings/security_trap_allow.conf",
        include_str!("../config/nginx/settings/security_trap_allow.conf"),
    ),
    (
        "settings/servers.conf",
        include_str!("../config/nginx/settings/servers.conf"),
    ),
    (
        "settings/subdomains.conf",
        include_str!("../config/nginx/settings/subdomains.conf"),
    ),
    (
        "settings/subfolders.conf",
        include_str!("../config/nginx/settings/subfolders.conf"),
    ),
    (
        "snippets/acme-challenge.conf.jinja",
        include_str!("../config/nginx/snippets/acme-challenge.conf.jinja"),
    ),
    (
        "snippets/proxy-backend-auth.conf",
        include_str!("../config/nginx/snippets/proxy-backend-auth.conf"),
    ),
    (
        "snippets/proxy-byte-ranges.conf",
        include_str!("../config/nginx/snippets/proxy-byte-ranges.conf"),
    ),
    (
        "snippets/proxy-events.conf",
        include_str!("../config/nginx/snippets/proxy-events.conf"),
    ),
    (
        "snippets/proxy-location.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-location.conf.jinja"),
    ),
    (
        "snippets/proxy-origin.conf",
        include_str!("../config/nginx/snippets/proxy-origin.conf"),
    ),
    (
        "snippets/proxy-request.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-request.conf.jinja"),
    ),
    (
        "snippets/proxy-routes.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-routes.conf.jinja"),
    ),
    (
        "snippets/proxy-site.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-site.conf.jinja"),
    ),
    (
        "snippets/proxy-streaming.conf",
        include_str!("../config/nginx/snippets/proxy-streaming.conf"),
    ),
    (
        "snippets/proxy-timeouts.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-timeouts.conf.jinja"),
    ),
    (
        "snippets/proxy-upgrade.conf",
        include_str!("../config/nginx/snippets/proxy-upgrade.conf"),
    ),
    (
        "snippets/proxy-upload.conf.jinja",
        include_str!("../config/nginx/snippets/proxy-upload.conf.jinja"),
    ),
    (
        "snippets/pwa-no-cache.conf",
        include_str!("../config/nginx/snippets/pwa-no-cache.conf"),
    ),
    (
        "snippets/restrict.conf.jinja",
        include_str!("../config/nginx/snippets/restrict.conf.jinja"),
    ),
    (
        "snippets/security-headers.conf",
        include_str!("../config/nginx/snippets/security-headers.conf"),
    ),
    (
        "snippets/security-headers.conf.jinja",
        include_str!("../config/nginx/snippets/security-headers.conf.jinja"),
    ),
    (
        "snippets/ssl.conf.jinja",
        include_str!("../config/nginx/snippets/ssl.conf.jinja"),
    ),
    (
        "templates/domain.conf.jinja",
        include_str!("../config/nginx/templates/domain.conf.jinja"),
    ),
    (
        "templates/subdomain.conf.jinja",
        include_str!("../config/nginx/templates/subdomain.conf.jinja"),
    ),
    (
        "templates/subfolder.conf.jinja",
        include_str!("../config/nginx/templates/subfolder.conf.jinja"),
    ),
];

pub fn global_path(config: &crate::config::AppConfig) -> std::path::PathBuf {
    config.nginx.inputs_dir.join("nginx.yaml")
}

/// Limit managed writes to the configured input and runtime trees.
pub(crate) fn ensure_managed_path(
    config: &crate::config::AppConfig,
    path: &std::path::Path,
) -> Result<()> {
    use std::path::Component;
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        bail!("managed nginx path must be normalized");
    }
    let base = if path.starts_with(&config.nginx.inputs_dir) {
        &config.nginx.inputs_dir
    } else {
        &config.nginx.root_dir
    };
    if std::fs::symlink_metadata(base).is_ok_and(|m| m.file_type().is_symlink())
        && (config.platform == crate::config::Platform::Linux || !base.canonicalize()?.is_dir())
    {
        bail!(
            "managed nginx root is not a supported directory alias: {}",
            base.display()
        );
    }
    nginx::ensure_no_symlink_ancestors(base, path)
}

/// Keep render-time filesystem defaults tied to configurable application paths,
/// including fixture paths in test mode.
pub fn with_path_defaults(
    mut settings: GlobalSettings,
    config: &crate::config::AppConfig,
) -> GlobalSettings {
    let daemon = settings.shared.entry("nginx_daemon").or_insert(true.into());
    if daemon.as_bool() == Some(false) {
        tracing::warn!(
            "nginx_daemon is disabled: foreground nginx prevents init.d startup scripts from continuing; enable it unless nginx is managed by a foreground supervisor"
        );
    }
    if let Some(var_dir) = config.nginx.log_dir.parent().and_then(|path| path.parent()) {
        settings
            .shared
            .entry("var_dir")
            .or_insert_with(|| var_dir.to_string_lossy().into_owned().into());
    }
    settings
        .shared
        .entry("acme_challenge_dir")
        .or_insert_with(|| {
            config
                .certificates
                .certs_dir
                .join("acme-challenge")
                .to_string_lossy()
                .into_owned()
                .into()
        });
    // Old installations may still carry this retired setting. Never use it.
    settings.shared.remove("default_certificate_dir");
    if config.platform == crate::config::Platform::Linux {
        settings.shared.entry("temp_dir").or_insert_with(|| {
            config
                .nginx
                .root_dir
                .parent()
                .unwrap_or(&config.nginx.root_dir)
                .join("tmp")
                .to_string_lossy()
                .into_owned()
                .into()
        });
    }
    settings
}

pub fn load_global(config: &crate::config::AppConfig) -> Result<GlobalSettings> {
    let path = global_path(config);
    ensure_managed_path(config, &path)?;
    let stored: NginxSettings = match std::fs::read_to_string(&path) {
        Ok(content) => crate::config_yaml::decode(&content)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => NginxSettings {
            http_access: Some(crate::nginx_ingress::HttpAccess::default()),
            ..Default::default()
        },
        Err(error) => return Err(error.into()),
    };
    let settings = with_path_defaults(
        GlobalSettings {
            shared: stored.global,
            site_defaults: stored.site_defaults,
            limit_policies: stored.limit_policies,
            allowed_ips: stored.allowed_ips.unwrap_or_default(),
            free_subdomains: stored.free_subdomains.unwrap_or_default(),
            listener_profiles: stored.listener_profiles,
            access_policies: stored.access_policies,
            http_access: stored.http_access,
        },
        config,
    );
    settings.validate()?;
    Ok(settings)
}

fn runtime_context(settings: &GlobalSettings, is_root: bool) -> Settings {
    let mut context = settings.shared.clone();
    context.insert("nginx_is_root".into(), is_root.into());
    context.entry("nginx_daemon").or_insert(true.into());
    context
}

/// Assemble all shared runtime output before mutating the active configuration.
/// Only versioned policy inputs are used; deployment overrides are data fragments.
pub fn shared_files(
    config: &crate::config::AppConfig,
    settings: &GlobalSettings,
) -> Result<BTreeMap<std::path::PathBuf, String>> {
    let settings = with_path_defaults(settings.clone(), config);
    settings.validate()?;
    crate::nginx_ingress::validate_tree(&settings, &crate::nginx_sites::load(config)?)?;
    let mut data = BTreeMap::new();
    let router = config.platform == crate::config::Platform::Asuswrt;
    for &(name, source) in BUNDLE {
        if name.starts_with("settings/") && !name.ends_with(".jinja") {
            if router
                && matches!(
                    name,
                    "settings/allowed_ips.txt"
                        | "settings/free_subdomains.txt"
                        | "settings/servers.conf"
                )
            {
                continue;
            }
            let path = config
                .nginx
                .inputs_dir
                .join(name.strip_prefix("settings/").unwrap());
            ensure_managed_path(config, &path)?;
            match std::fs::read_to_string(path) {
                Ok(content) => {
                    data.insert(name.into(), content);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    data.insert(name.into(), source.into());
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    // Saved managed targets override generated map fragments; retain custom rows.
    for (key, site) in crate::nginx_sites::load(config)?.sites {
        let name = site.object_name(&key)?;
        validate_limit_references(&site.settings, &settings.limit_policies)?;
        let names = site
            .server_name
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let keys = if site.kind == NginxObjectKind::Subfolder {
            vec![nginx::subfolder_map_key(&name)?]
        } else {
            nginx::normalize_server_names(site.kind, &site.domain, &name, &names)?
        };
        let fragment = match site.kind {
            NginxObjectKind::Domain => "settings/domains.conf",
            NginxObjectKind::Subdomain => "settings/subdomains.conf",
            NginxObjectKind::Subfolder => "settings/subfolders.conf",
        };
        let previous = data.entry(fragment.into()).or_default();
        let mut content = previous
            .lines()
            .filter(|line| {
                !keys.iter().any(|key| {
                    line.split_whitespace().next().is_some_and(|entry| {
                        if site.kind == NginxObjectKind::Subfolder {
                            entry == key
                        } else {
                            entry.eq_ignore_ascii_case(key)
                        }
                    })
                })
            })
            .fold(String::new(), |mut content, line| {
                content.push_str(line);
                content.push('\n');
                content
            });
        if let Some(upstream) = site.upstream.filter(|value| !value.trim().is_empty()) {
            for key in keys {
                content.push_str(&format!("{key} {upstream};\n"));
            }
        }
        *previous = content;
    }
    data.insert(
        "settings/allowed_ips.txt".into(),
        settings.allowed_ips.join("\n"),
    );
    data.insert(
        "settings/free_subdomains.txt".into(),
        settings.free_subdomains.join("\n"),
    );
    if router {
        data.insert(
            "settings/servers.conf".into(),
            nginx::server_names_fragment(config)?,
        );
    }
    let env = environment(&data)?;
    // SAFETY: geteuid has no arguments or memory safety requirements.
    let mut context = runtime_context(&settings, unsafe { libc::geteuid() == 0 });
    context.insert(
        "limit_policies".into(),
        serde_json::to_value(&settings.limit_policies)?,
    );
    context.insert(
        "pid_path".into(),
        config.nginx.pid_path.to_string_lossy().into_owned().into(),
    );
    context.insert(
        "error_log_path".into(),
        config
            .nginx
            .log_dir
            .join("error.log")
            .to_string_lossy()
            .into_owned()
            .into(),
    );
    context.entry("acme_challenge_dir").or_insert_with(|| {
        config
            .certificates
            .certs_dir
            .join("acme-challenge")
            .to_string_lossy()
            .into_owned()
            .into()
    });
    let mut files = BTreeMap::new();
    for &(name, source) in BUNDLE {
        let runtime = name == "nginx.conf.jinja"
            || name == "resolver.conf.jinja"
            || name.starts_with("conf.d/")
            || name.starts_with("net-warden/")
            || [
                "snippets/ssl.conf.jinja",
                "snippets/acme-challenge.conf.jinja",
                "snippets/restrict.conf.jinja",
                "snippets/security-headers.conf",
            ]
            .contains(&name);
        if !runtime {
            continue;
        }
        let output = name.strip_suffix(".jinja").unwrap_or(name);
        let path = match name {
            "nginx.conf.jinja" => config.nginx.config_path.clone(),
            "conf.d/02_domain_upstream_map.conf" => config.nginx.domain_upstream_map_path.clone(),
            "conf.d/03_subdomain_upstream_map.conf.jinja" => {
                config.nginx.subdomain_upstream_map_path.clone()
            }
            "conf.d/04_subfolder_upstream_map.conf.jinja" => {
                config.nginx.subfolder_upstream_map_path.clone()
            }
            "conf.d/05-http-to-https.conf.jinja" => config.nginx.http_forwarder_path.clone(),
            _ => config.nginx.root_dir.join(output),
        };
        let content = if name.ends_with(".jinja") {
            env.get_template(name)?
                .render(minijinja::value::Serde(&context))?
        } else {
            source.into()
        };
        files.insert(path, content);
    }
    for (name, content) in data {
        if !router
            || !matches!(
                name.as_str(),
                "settings/allowed_ips.txt"
                    | "settings/free_subdomains.txt"
                    | "settings/servers.conf"
            )
        {
            files.insert(
                config
                    .nginx
                    .inputs_dir
                    .join(name.strip_prefix("settings/").unwrap()),
                content.clone(),
            );
        }
        // Only concrete native includes are deployed to the nginx runtime tree.
        if name.ends_with(".conf") {
            files.insert(config.nginx.root_dir.join(name), content);
        }
    }
    files.insert(global_path(config), encode_global(&settings)?);
    files.extend(crate::nginx_ingress::runtime_files(config, &settings)?);
    Ok(files)
}

/// Rolls back every file if a write, nginx test, or reload fails.
/// Callers serialize mutations with AppState::nginx_lock.
pub struct FileTransaction {
    previous: Vec<(std::path::PathBuf, Option<FileBackup>)>,
    committed: bool,
}

struct FileBackup {
    bytes: Vec<u8>,
    permissions: std::fs::Permissions,
    inode: u64,
}

fn backup_file(path: &std::path::Path) -> Result<Option<FileBackup>> {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(mut file) => {
            let metadata = file.metadata()?;
            anyhow::ensure!(
                metadata.is_file(),
                "managed file is not regular: {}",
                path.display()
            );
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(Some(FileBackup {
                bytes,
                permissions: metadata.permissions(),
                inode: metadata.ino(),
            }))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl FileTransaction {
    /// Capture inputs/output before a multi-step object workflow mutates them.
    pub(crate) fn capture(
        config: &crate::config::AppConfig,
        paths: impl IntoIterator<Item = std::path::PathBuf>,
    ) -> Result<Self> {
        let mut previous = Vec::new();
        for path in paths {
            ensure_managed_path(config, &path)?;
            let bytes = backup_file(&path)?;
            previous.push((path, bytes));
        }
        Ok(Self {
            previous,
            committed: false,
        })
    }

    pub(crate) fn changed(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.previous.iter().any(|(path, previous)| {
            std::fs::read(path).ok().as_ref() != previous.as_ref().map(|backup| &backup.bytes)
                || std::fs::metadata(path).ok().map(|metadata| metadata.ino())
                    != previous.as_ref().map(|backup| backup.inode)
        })
    }

    pub fn apply(
        config: &crate::config::AppConfig,
        files: BTreeMap<std::path::PathBuf, String>,
    ) -> Result<Self> {
        Self::apply_with_removals(config, files, &[])
    }

    /// Certificate deployment is a separate trust boundary: the fixed named
    /// PEM files may be administrator-linked to a shared certificate store.
    /// Resolve them before taking the rollback snapshot; never replace links.
    pub(crate) fn apply_router_certificates(
        files: BTreeMap<std::path::PathBuf, String>,
    ) -> Result<Self> {
        let mut resolved = BTreeMap::new();
        for (path, content) in files {
            let target = crate::util::trusted_file_path(&path)?;
            anyhow::ensure!(
                resolved.insert(target, (path, content)).is_none(),
                "multiple certificate files resolve to the same target"
            );
        }
        let mut previous = Vec::new();
        for (target, (_, content)) in &resolved {
            let backup = backup_file(target)?;
            use std::os::unix::fs::PermissionsExt;
            let private =
                resolved[target].0.file_name().and_then(|n| n.to_str()) == Some("privkey.pem");
            if backup.as_ref().is_some_and(|old| {
                old.bytes == content.as_bytes()
                    && (!private || old.permissions.mode() & 0o777 == 0o600)
            }) {
                continue;
            }
            previous.push((target.clone(), backup));
        }
        let mut transaction = Self {
            previous: Vec::new(),
            committed: false,
        };
        for (target, backup) in previous {
            let (path, content) = &resolved[&target];
            anyhow::ensure!(
                crate::util::trusted_file_path(path)? == target,
                "certificate destination changed: {}",
                path.display()
            );
            transaction.previous.push((target, backup));
            let mode = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| *name == "privkey.pem")
                .map(|_| 0o600);
            crate::util::write_trusted_file(path, content.as_bytes(), mode)?;
        }
        Ok(transaction)
    }

    fn apply_with_removals(
        config: &crate::config::AppConfig,
        files: BTreeMap<std::path::PathBuf, String>,
        removals: &[std::path::PathBuf],
    ) -> Result<Self> {
        // Preflight before arming rollback: a rejected later path must not
        // rewrite earlier files that were never modified.
        let mut previous = BTreeMap::new();
        for path in files.keys().chain(removals) {
            ensure_managed_path(config, path)?;
            previous.insert(path.clone(), backup_file(path)?);
        }
        let mut transaction = Self {
            previous: Vec::new(),
            committed: false,
        };
        if let Some(content) = files.get(&global_path(config)) {
            let settings: NginxSettings = crate::config_yaml::decode(content)?;
            GlobalSettings {
                shared: settings.global.clone(),
                site_defaults: settings.site_defaults,
                limit_policies: settings.limit_policies,
                allowed_ips: settings.allowed_ips.unwrap_or_default(),
                free_subdomains: settings.free_subdomains.unwrap_or_default(),
                listener_profiles: settings.listener_profiles,
                access_policies: settings.access_policies,
                http_access: settings.http_access,
            }
            .validate()?;
            if let Some(path) = settings.global.get("temp_dir").and_then(Value::as_str) {
                let path = std::path::Path::new(path);
                if path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    bail!("nginx temp_dir must not contain parent traversal");
                }
                // Entware's configured deployment prefix (normally /opt) can itself
                // resolve through firmware-managed links. As with managed writes,
                // trust that prefix while rejecting links below it in the temp path.
                let base = config
                    .nginx
                    .root_dir
                    .ancestors()
                    .find(|base| path.starts_with(base))
                    .ok_or_else(|| {
                        anyhow::anyhow!("temp_dir and nginx root require an absolute path")
                    })?;
                if let Err(error) = nginx::ensure_no_symlink_ancestors(base, path) {
                    bail!("invalid nginx temp_dir {}: {error}", path.display());
                }
                std::fs::create_dir_all(path)?;
            }
        }
        for (path, content) in files {
            use std::os::unix::fs::PermissionsExt;
            ensure_managed_path(config, &path)?;
            let private_key = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("privkey") && name.ends_with(".pem"));
            if config.platform == crate::config::Platform::Asuswrt {
                let target = crate::util::trusted_file_path(&path)?;
                let mode = if private_key {
                    0o600
                } else {
                    std::fs::metadata(&target).map_or(0o644, |m| m.permissions().mode())
                };
                crate::util::publish_physical_file(&target, content.as_bytes(), mode, None, true)?;
            } else if private_key {
                let permissions = std::fs::Permissions::from_mode(0o600);
                nginx::atomic_write_with_permissions(
                    &path,
                    content.as_bytes(),
                    Some(&permissions),
                )?;
            } else {
                nginx::atomic_write(&path, content.as_bytes())?;
            }
            if let Some(original) = previous.remove(&path) {
                transaction.previous.push((path, original));
            }
        }
        for path in removals {
            ensure_managed_path(config, path)?;
            if config.platform == crate::config::Platform::Asuswrt {
                crate::util::unlink_trusted_entry(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
            if let Some(original) = previous.remove(path) {
                transaction.previous.push((path.clone(), original));
            }
        }
        Ok(transaction)
    }

    pub fn commit(mut self) {
        self.committed = true;
    }

    pub(crate) fn mark_committed(&mut self) {
        self.committed = true;
    }

    pub fn rollback(&mut self) -> Result<()> {
        for (path, content) in self.previous.iter().rev() {
            match content {
                Some(backup) => nginx::atomic_write_with_permissions(
                    path,
                    &backup.bytes,
                    Some(&backup.permissions),
                )?,
                None => match std::fs::remove_file(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                },
            }
        }
        self.committed = true;
        Ok(())
    }
}

impl Drop for FileTransaction {
    fn drop(&mut self) {
        if !self.committed {
            if let Err(error) = self.rollback() {
                tracing::error!(%error, "failed to roll back nginx files");
            }
        }
    }
}

/// Install the bundled main configuration, backing up an existing different file.
/// Saved inputs and other existing shared files are preserved.
pub async fn bootstrap(config: &crate::config::AppConfig) -> Result<bool> {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let root = &config.nginx.root_dir;
    nginx::ensure_no_symlink_ancestors(root, &config.nginx.config_path)?;
    if config.test_mode {
        bail!("init-nginx requires a real deployment; use an isolated Linux config for testing");
    }
    let mut global = load_global(config)?;
    let var_dir = config
        .nginx
        .log_dir
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| anyhow::anyhow!("nginx log path requires a runtime directory"))?;
    global
        .shared
        .entry("var_dir")
        .or_insert_with(|| var_dir.to_string_lossy().into_owned().into());
    let mut files = shared_files(config, &global)?;
    let previous_main = backup_file(&config.nginx.config_path)?;
    let main_unchanged = previous_main
        .as_ref()
        .is_some_and(|previous| previous.bytes == files[&config.nginx.config_path].as_bytes());
    for (name, content) in [
        ("mime.types", include_str!("../config/nginx/mime.types")),
        ("dhparams.pem", include_str!("../config/nginx/dhparams.pem")),
    ] {
        files.insert(root.join(name), content.into());
    }
    // Refresh the managed rejection server on upgrade, even if nginx.conf is current.
    // Retain administrator-authored fragments and saved inputs.
    let default_drop = root.join("net-warden/default-drop.conf");
    files.retain(|path, content| {
        if path == &config.nginx.config_path {
            return !main_unchanged;
        }
        match fs::symlink_metadata(path) {
            // Let the transaction report inaccessible paths or blocked parents.
            Err(_) => true,
            Ok(metadata) if path == &default_drop && metadata.is_file() => {
                fs::read_to_string(path).is_ok_and(|old| {
                    (old.starts_with("# Managed ingress defaults.")
                        || old.contains("# DEFAULT DROP SERVER — catches all requests to unknown/unregistered hostnames"))
                        && old != *content
                })
            }
            _ => false,
        }
    });
    if files.is_empty() {
        return Ok(false);
    }
    for directory in [
        &config.nginx.domains_available_dir,
        &config.nginx.domains_enabled_dir,
        &root.join("module.d"),
    ] {
        nginx::ensure_no_symlink_ancestors(root, directory)?;
        fs::create_dir_all(directory)?;
    }
    for directory in [
        &config.nginx.log_dir,
        config.nginx.pid_path.parent().unwrap_or(root),
        &var_dir.join("log/nginx"),
    ] {
        fs::create_dir_all(directory)?;
    }
    // Save the original before atomically replacing it. Keeping the original
    // path present also lets FileTransaction roll it back on any write failure.
    let backup = if let Some(previous) = previous_main.filter(|_| !main_unchanged) {
        let mut name = config
            .nginx
            .config_path
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("nginx config path has no filename"))?
            .to_os_string();
        name.push(format!(".before-maestro-{}", uuid::Uuid::new_v4().simple()));
        let backup = config.nginx.config_path.with_file_name(name);
        ensure_managed_path(config, &backup)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(previous.permissions.mode())
            .open(&backup)?;
        let result = (|| -> std::io::Result<()> {
            file.set_permissions(previous.permissions)?;
            file.write_all(&previous.bytes)?;
            file.sync_all()
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&backup);
            return Err(error.into());
        }
        Some(backup)
    } else {
        None
    };
    let transaction = FileTransaction::apply(config, files)?;
    transaction.commit();
    if let Some(backup) = backup {
        println!("previous nginx configuration saved to {}", backup.display());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bootstrap_config(root: &std::path::Path) -> crate::config::AppConfig {
        let mut config = crate::config::AppConfig::default();
        config
            .apply_test_mode(&root.join("test-fixtures/etc/maestro/maestro.yaml"))
            .unwrap();
        config.test_mode = false;
        std::fs::create_dir_all(&config.nginx.root_dir).unwrap();
        config
    }

    #[tokio::test]
    async fn bootstrap_restores_original_main_when_shared_file_install_fails() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let config = bootstrap_config(temp.path());
        fs::write(&config.nginx.config_path, b"original config\xff").unwrap();
        fs::set_permissions(&config.nginx.config_path, fs::Permissions::from_mode(0o640)).unwrap();
        // The output is missing, but its parent is an ordinary file: applying
        // the shared outputs will fail after the original main was backed up.
        fs::write(config.nginx.root_dir.join("snippets"), "blocked parent").unwrap();
        assert!(bootstrap(&config).await.is_err());
        assert_eq!(
            fs::read(&config.nginx.config_path).unwrap(),
            b"original config\xff"
        );
        assert_eq!(
            fs::metadata(&config.nginx.config_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }

    #[tokio::test]
    async fn bootstrap_preserves_existing_certificates_through_directory_and_file_symlinks() {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        for link_directory in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let config = bootstrap_config(temp.path());
            let certificates = config.nginx.root_dir.join("certs/default");
            let external = temp.path().join("external-certificates");
            fs::create_dir_all(&certificates).unwrap();
            fs::write(certificates.join("privkey.pem"), "test key").unwrap();
            fs::write(certificates.join("fullchain.pem"), "test certificate").unwrap();
            fs::rename(&certificates, &external).unwrap();
            let key = external.join("privkey.pem");
            fs::set_permissions(&key, fs::Permissions::from_mode(0o640)).unwrap();
            if link_directory {
                fs::remove_dir(config.nginx.root_dir.join("certs")).unwrap();
                let store = temp.path().join("certificate-store");
                fs::create_dir(&store).unwrap();
                fs::rename(&external, store.join("default")).unwrap();
                symlink(&store, config.nginx.root_dir.join("certs")).unwrap();
            } else {
                fs::create_dir(&certificates).unwrap();
                for name in ["privkey.pem", "fullchain.pem"] {
                    symlink(external.join(name), certificates.join(name)).unwrap();
                }
            }
            assert!(bootstrap(&config).await.unwrap());
            assert_eq!(
                fs::read_to_string(certificates.join("privkey.pem")).unwrap(),
                "test key"
            );
            assert_eq!(
                fs::read_to_string(certificates.join("fullchain.pem")).unwrap(),
                "test certificate"
            );
            assert_eq!(
                fs::metadata(certificates.join("privkey.pem"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o640
            );
            let link = if link_directory {
                config.nginx.root_dir.join("certs")
            } else {
                certificates.join("privkey.pem")
            };
            assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        }
    }

    #[tokio::test]
    async fn bootstrap_ignores_retired_fallback_and_upgrades_managed_rejection_server() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let config = bootstrap_config(temp.path());
        let store = temp.path().join("certificate-store");
        fs::create_dir_all(store.join("example_test")).unwrap();
        fs::write(store.join("example_test/privkey.pem"), "domain key").unwrap();
        symlink(&store, config.nginx.root_dir.join("certs")).unwrap();
        fs::create_dir_all(&config.nginx.inputs_dir).unwrap();
        fs::write(
            global_path(&config),
            "global:\n  default_certificate_dir: /missing/fallback\n",
        )
        .unwrap();
        assert!(bootstrap(&config).await.unwrap());
        let rejection = config.nginx.root_dir.join("net-warden/default-drop.conf");
        let generated = fs::read_to_string(&rejection).unwrap();
        assert!(generated.contains("ssl_reject_handshake on;"));
        assert!(!generated.contains("ssl_certificate"));
        assert!(!store.join("default").exists());
        let old = generated.replace(
            "ssl_reject_handshake on;",
            "ssl_certificate /missing/fallback/fullchain.pem;\n ssl_reject_handshake on;",
        );
        fs::write(&rejection, old).unwrap();
        assert!(bootstrap(&config).await.unwrap());
        assert_eq!(fs::read_to_string(&rejection).unwrap(), generated);
        assert!(!bootstrap(&config).await.unwrap());
        assert_eq!(
            fs::read_to_string(store.join("example_test/privkey.pem")).unwrap(),
            "domain key"
        );
        assert_eq!(fs::read_dir(&store).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn bootstrap_rejects_a_symlink_main_without_changing_its_target() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let config = bootstrap_config(temp.path());
        let target = temp.path().join("authored.conf");
        fs::write(&target, "authored configuration").unwrap();
        symlink(&target, &config.nginx.config_path).unwrap();
        assert!(bootstrap(&config).await.is_err());
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "authored configuration"
        );
        assert!(
            fs::symlink_metadata(&config.nginx.config_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    fn transaction_config(root: &std::path::Path) -> crate::config::AppConfig {
        let mut config = crate::config::AppConfig::default();
        config.nginx.root_dir = root.join("nginx");
        config.nginx.inputs_dir = root.join("maestro/nginx");
        std::fs::create_dir_all(config.nginx.root_dir.join("settings")).unwrap();
        config
    }

    #[test]
    fn router_certificate_transaction_preserves_directory_and_file_links() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("store");
        fs::create_dir(&store).unwrap();
        let certificate = store.join("version.pem");
        fs::write(&certificate, "old").unwrap();
        symlink("version.pem", store.join("fullchain.pem")).unwrap();
        let alias = temp.path().join("certs");
        symlink(&store, &alias).unwrap();
        let link = alias.join("fullchain.pem");
        let mut transaction =
            FileTransaction::apply_router_certificates([(link.clone(), "new".into())].into())
                .unwrap();
        assert_eq!(fs::read(&certificate).unwrap(), b"new");
        assert_eq!(
            fs::read_link(&link).unwrap(),
            std::path::Path::new("version.pem")
        );
        transaction.rollback().unwrap();
        assert_eq!(fs::read(&certificate).unwrap(), b"old");
        assert!(fs::symlink_metadata(&alias).unwrap().is_symlink());
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    #[test]
    fn certificate_transaction_publishes_private_keys_as_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let config = transaction_config(root.path());
        let path = config.nginx.root_dir.join("certs/example/privkey.pem");
        FileTransaction::apply(&config, [(path.clone(), "private key".into())].into())
            .unwrap()
            .commit();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn router_transaction_accepts_explicit_root_aliases() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let config = transaction_config(temp.path());
        let physical = temp.path().join("physical");
        let inputs = physical.join("inputs");
        let runtime = physical.join("runtime");
        fs::create_dir_all(&inputs).unwrap();
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(config.nginx.inputs_dir.parent().unwrap()).unwrap();
        fs::remove_dir_all(&config.nginx.root_dir).unwrap();
        symlink(&inputs, &config.nginx.inputs_dir).unwrap();
        symlink(&runtime, &config.nginx.root_dir).unwrap();
        let file = config.nginx.root_dir.join("managed.conf");
        FileTransaction::apply(&config, [(file, "content".into())].into())
            .unwrap()
            .commit();
        assert_eq!(fs::read(runtime.join("managed.conf")).unwrap(), b"content");
        assert!(
            fs::symlink_metadata(&config.nginx.root_dir)
                .unwrap()
                .is_symlink()
        );
    }

    #[test]
    fn transaction_spans_inputs_and_runtime_and_rejects_symlinks() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let config = transaction_config(temp.path());
        fs::create_dir_all(&config.nginx.inputs_dir).unwrap();
        let input = config.nginx.inputs_dir.join("domains.conf");
        let runtime = config.nginx.root_dir.join("settings/domains.conf");
        fs::write(&input, "old input").unwrap();
        fs::write(&runtime, "old runtime").unwrap();
        let transaction = FileTransaction::apply(
            &config,
            [
                (input.clone(), "new input".into()),
                (runtime.clone(), "new runtime".into()),
            ]
            .into(),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&input).unwrap(), "new input");
        assert_eq!(fs::read_to_string(&runtime).unwrap(), "new runtime");
        drop(transaction);
        assert_eq!(fs::read_to_string(&input).unwrap(), "old input");
        assert_eq!(fs::read_to_string(&runtime).unwrap(), "old runtime");
        let outside = temp.path().join("outside");
        fs::write(&outside, "outside").unwrap();
        let link = config.nginx.inputs_dir.join("nginx.yaml");
        symlink(&outside, &link).unwrap();
        assert!(load_global(&config).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "outside");
        assert!(
            FileTransaction::apply(
                &config,
                [(temp.path().join("outside.conf"), "bad".into())].into()
            )
            .is_err()
        );
    }

    fn limits() -> GlobalSettings {
        serde_json::from_value(json!({"limit_policies": {
            "assets": {"rate":"100r/s", "burst":500, "nodelay":true, "connections":50},
            "api": {"rate":"5r/m", "burst":0, "nodelay":false, "connections":3}
        }}))
        .unwrap()
    }

    #[test]
    fn named_limits_resolve_nested_policies_and_supplements() {
        let global = limits();
        let settings = json!({"limit_policy":"assets", "routes":[
            {"path":"/api", "limit_policy":"api", "rate_limit":{"zone":"wplogin","burst":3}, "children":[
                {"path":"/api/nested"}, {"path":"/api/default", "limit_policy":"default"}
            ]}
        ]}).as_object().unwrap().clone();
        let rendered = render_site(
            &global,
            &settings,
            NginxObjectKind::Subdomain,
            "example.test",
            "app",
            &[],
        )
        .unwrap();
        assert_eq!(
            rendered
                .matches("limit_req zone=rh_req_assets burst=500 nodelay;")
                .count(),
            1
        );
        assert_eq!(rendered.matches("limit_req zone=rh_req_api;").count(), 2);
        assert_eq!(rendered.matches("limit_conn rh_conn_api 3;").count(), 2);
        assert_eq!(
            rendered
                .matches("limit_req zone=wplogin burst=3 nodelay;")
                .count(),
            3
        );
        assert_eq!(
            rendered
                .matches("limit_req zone=global_rate burst=60 nodelay;")
                .count(),
            1
        );
        let defaults = render_site(
            &GlobalSettings::default(),
            &Settings::new(),
            NginxObjectKind::Subdomain,
            "example.test",
            "app",
            &[],
        )
        .unwrap();
        assert!(defaults.contains("limit_conn per_client_conn 30;"));
        assert!(defaults.contains("limit_req zone=global_rate burst=60 nodelay;"));
        let mut inherited = global.clone();
        inherited.site_defaults = json!({"limit_policy":"api"}).as_object().unwrap().clone();
        let output = render_site(
            &inherited,
            &Settings::new(),
            NginxObjectKind::Subfolder,
            "example.test",
            "app",
            &[],
        )
        .unwrap();
        assert!(output.contains("limit_req zone=rh_req_api;"));
    }

    #[test]
    fn invalid_limit_policies_and_references_are_rejected() {
        for policy in [
            json!({"rate":"0r/s","burst":1,"nodelay":true,"connections":1}),
            json!({"rate":"1r/s;bad","burst":1,"nodelay":true,"connections":1}),
            json!({"rate":"1r/s","burst":100001,"nodelay":true,"connections":1}),
            json!({"rate":"1r/s","burst":1,"nodelay":true,"connections":0}),
        ] {
            let global: GlobalSettings =
                serde_json::from_value(json!({"limit_policies":{"test":policy}})).unwrap();
            assert!(global.validate().is_err());
        }
        for name in ["default", "bad;", ""] {
            let mut global = limits();
            global
                .limit_policies
                .insert(name.into(), global.limit_policies["api"].clone());
            assert!(global.validate().is_err());
        }
        for value in [
            json!({"limit_policy":null}),
            json!({"limit_policy":{}}),
            json!({"limit_policy":"bad;"}),
        ] {
            assert!(validate_site(value.as_object().unwrap()).is_err());
        }
        let settings = json!({"routes":[{"path":"/parent","children":[{"path":"/parent/child","limit_policy":"missing"}]}]}).as_object().unwrap().clone();
        assert!(
            render_site(
                &limits(),
                &settings,
                NginxObjectKind::Subfolder,
                "example.test",
                "app",
                &[]
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<GlobalSettings>(
                json!({"limit_policies":{"test":{"rate":"1r/s","burst":1,"connections":1}}})
            )
            .is_err()
        );
        assert!(serde_json::from_value::<GlobalSettings>(json!({"limit_policies":{"test":{"rate":"1r/s","burst":1,"nodelay":true,"connections":1,"unknown":true}}})).is_err());
    }

    #[test]
    fn named_limit_persistence_and_zone_accounting() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = crate::config::AppConfig::default();
        config.nginx.root_dir = temp.path().into();
        config.nginx.inputs_dir = temp.path().join("maestro/nginx");
        let mut global = limits();
        global.site_defaults = json!({"limit_policy":"api"}).as_object().unwrap().clone();
        let files = shared_files(&config, &global).unwrap();
        let zones = &files[&temp.path().join("conf.d/00-limit-policies.conf")];
        for name in ["assets", "api"] {
            assert!(zones.contains(&format!("$binary_remote_addr zone=rh_req_{name}:1m")));
            assert!(zones.contains(&format!("$binary_remote_addr zone=rh_conn_{name}:1m")));
        }
        std::fs::create_dir_all(&config.nginx.inputs_dir).unwrap();
        std::fs::write(global_path(&config), encode_global(&global).unwrap()).unwrap();
        let restored = load_global(&config).unwrap();
        assert_eq!(
            serde_json::to_value(&restored.limit_policies).unwrap(),
            serde_json::to_value(&global.limit_policies).unwrap()
        );
        assert_eq!(
            shared_files(&config, &restored).unwrap()
                [&temp.path().join("conf.d/00-limit-policies.conf")],
            *zones
        );
        let site = crate::nginx_sites::Site {
            kind: NginxObjectKind::Subdomain,
            domain: "example.test".into(),
            name: Some("app".into()),
            server_name: "app.example.test".into(),
            subfolder: None,
            upstream: Some("http://127.0.0.1:8080".into()),
            enabled: false,
            settings: json!({"limit_policy":"assets"})
                .as_object()
                .unwrap()
                .clone(),
        };
        crate::nginx_sites::save(&config, site.kind, &site.domain, "app", Some(site.clone()))
            .unwrap()
            .commit();
        let saved = crate::nginx_sites::find(&config, site.kind, &site.domain, "app")
            .unwrap()
            .unwrap();
        assert_eq!(saved.settings["limit_policy"], "assets");
        assert!(!saved.enabled);
        let mut removed = restored.clone();
        removed.limit_policies.remove("assets");
        removed.validate().unwrap();
        assert!(shared_files(&config, &removed).is_err());
    }

    #[test]
    fn renders_every_base_combination_and_preserves_false_and_zero() {
        let global = GlobalSettings::default();
        for kind in [
            NginxObjectKind::Domain,
            NginxObjectKind::Subdomain,
            NginxObjectKind::Subfolder,
        ] {
            for bits in 0..64 {
                let mut settings = Settings::new();
                for (i, key) in [
                    "enable_lanonly",
                    "enable_large_upload",
                    "enable_longlived",
                    "enable_streaming",
                    "enable_byte_ranges",
                ]
                .iter()
                .enumerate()
                {
                    settings.insert((*key).into(), ((bits & (1 << i)) != 0).into());
                }
                settings.insert(
                    "cache_policy".into(),
                    (if bits & 32 != 0 { "pwa" } else { "inherit" }).into(),
                );
                settings.insert("disable_root".into(), false.into());
                settings.insert("large_upload_max_body_size".into(), "0".into());
                let content =
                    render_site(&global, &settings, kind, "example.test", "app", &[]).unwrap();
                assert!(!content.contains("{%"));
                assert!(!content.contains("{{"));
                assert_eq!(site_settings(&content).unwrap(), Some(settings));
                if bits & 2 != 0 {
                    assert!(content.contains("client_max_body_size 0;"));
                }
            }
        }
    }

    #[test]
    fn rejects_removed_cache_switches_in_sites_and_nested_routes() {
        for key in ["enable_pwa", "enable_no_cache", "output"] {
            let settings = [(key.to_string(), json!(true))].into_iter().collect();
            assert!(validate_site(&settings).is_err());
            let settings = json!({"routes": [{"path": "/parent", "children": [{"path": "/parent/child", key: true}]}]}).as_object().unwrap().clone();
            assert!(validate_site(&settings).is_err());
        }
    }

    #[test]
    fn lists_are_read_only_from_current_toml() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = crate::config::AppConfig::default();
        config.nginx.root_dir = temp.path().into();
        config.nginx.inputs_dir = temp.path().join("maestro/nginx");
        std::fs::create_dir(temp.path().join("settings")).unwrap();
        std::fs::write(temp.path().join("settings/allowed_ips.txt"), "192.0.2.0/24").unwrap();
        std::fs::write(
            temp.path().join("settings/free_subdomains.txt"),
            "example.test",
        )
        .unwrap();
        let settings = load_global(&config).unwrap();
        assert!(settings.allowed_ips.is_empty());
        assert!(settings.free_subdomains.is_empty());
    }

    #[test]
    fn renders_route_inheritance_and_spa_macros() {
        let settings = json!({"enable_lanonly": false, "disable_root": false, "cache_policy": "pwa", "spa_fallback": "/index.html", "routes": [{"path": "/admin", "enable_lanonly": true, "spa_fallback": "", "children": [{"path": "/admin/quiet", "access_log": false}]}, {"path": "/events", "proxy_transport": "sse"}]}).as_object().unwrap().clone();
        let content = render_site(
            &GlobalSettings::default(),
            &settings,
            NginxObjectKind::Subfolder,
            "example.test",
            "app",
            &[],
        )
        .unwrap();
        assert!(content.contains("/app/admin"));
        assert!(content.contains("proxy_buffering off;"));
        assert!(content.contains("if=$log_traps_only;"));
        assert!(content.contains("@rh_"));
    }

    #[test]
    fn renders_restricted_sessions_under_a_location() {
        let settings = json!({
            "access_policy": "public",
            "routes": [{"path": "/media", "enable_restricted_sessions": true}]
        })
        .as_object()
        .unwrap()
        .clone();
        let content = render_site(
            &GlobalSettings {
                allowed_ips: vec!["127.0.0.1/32".into()],
                ..GlobalSettings::default()
            },
            &settings,
            NginxObjectKind::Subfolder,
            "example.test",
            "app",
            &[],
        )
        .unwrap();
        assert!(content.contains("location ^~ /app/media/Sessions {"));
        assert!(content.contains("if=$log_traps_only;"));
        assert!(!content.contains("location ^~ /app/Sessions {"));
    }

    #[test]
    fn rejects_ancestor_competitors_for_restricted_sessions() {
        let mut settings = json!({
            "access_policy": "public",
            "routes": [{"path": "/media", "children": [
                {"path": "/media/player", "enable_restricted_sessions": true}
            ]}]
        })
        .as_object()
        .unwrap()
        .clone();
        let global = GlobalSettings::default();
        let render = |settings: &Settings| {
            render_site(
                &global,
                settings,
                NginxObjectKind::Subfolder,
                "example.test",
                "app",
                &[],
            )
        };
        assert!(
            render(&settings)
                .unwrap()
                .contains("location ^~ /app/media/player/Sessions {")
        );
        for path in ["/media/player/Sessions", "/media/player"] {
            settings
                .get_mut("routes")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(json!({"path": path}));
            let error = render(&settings).unwrap_err();
            assert!(
                error.to_string().contains("Restricted Sessions conflicts"),
                "{error:#}"
            );
            settings
                .get_mut("routes")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .pop();
        }
    }

    #[test]
    fn renders_frame_options_for_sites_and_routes() {
        let global = GlobalSettings {
            site_defaults: json!({"x_frame_options": "upstream"})
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        };
        for kind in [
            NginxObjectKind::Domain,
            NginxObjectKind::Subdomain,
            NginxObjectKind::Subfolder,
        ] {
            let name = if kind == NginxObjectKind::Domain {
                "example.test"
            } else {
                "app"
            };
            let settings = json!({"disable_root": false, "cache_policy": "no_cache", "spa_fallback": "/index.html", "routes": [{"path": "/blocked", "x_frame_options": "deny", "children": [{"path": "/blocked/connector", "x_frame_options": "upstream"}]}]}).as_object().unwrap().clone();
            let rendered =
                render_site(&global, &settings, kind, "example.test", name, &[]).unwrap();
            assert!(
                !rendered.contains("add_header X-Frame-Options                   \"SAMEORIGIN\"")
            );
            assert_eq!(rendered.matches("add_header X-Frame-Options").count(), 2);
            assert!(rendered.contains("add_header X-Frame-Options                   \"DENY\""));
            assert!(rendered.contains("add_header X-Content-Type-Options"));
            let defaults = json!({"disable_root": false}).as_object().unwrap().clone();
            let rendered = render_site(
                &GlobalSettings::default(),
                &defaults,
                kind,
                "example.test",
                name,
                &[],
            )
            .unwrap();
            assert!(
                rendered.contains("add_header X-Frame-Options                   \"SAMEORIGIN\"")
            );
        }
    }

    #[test]
    fn rejects_injection_and_unknown_options() {
        for value in [
            json!({"client_max_body_size": "0; include evil;"}),
            json!({"enable_lanonly": "false"}),
            json!({"routes": [{"path": "/admin;"}]}),
            json!({"template": "old"}),
            json!({"proxy_transport": "ftp"}),
            json!({"x_frame_options": "inherit"}),
            json!({"x_frame_options": "ALLOW-FROM"}),
            json!({"routes": [{"path": "/connector", "x_frame_options": false}]}),
        ] {
            assert!(validate_site(value.as_object().unwrap()).is_err());
        }
        let global = GlobalSettings {
            shared: json!({"router_ip": "127.0.0.1;"})
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        };
        assert!(global.validate().is_err());
    }

    #[test]
    fn deployment_data_cannot_replace_policy() {
        let mut data = BTreeMap::new();
        data.insert("settings/proxy.jinja".into(), "invalid policy".into());
        data.insert("settings/allowed_ips.txt".into(), "192.0.2.0/24\n".into());
        let env = environment(&data).unwrap();
        let rendered = env
            .get_template("snippets/restrict.conf.jinja")
            .unwrap()
            .render(())
            .unwrap();
        assert!(rendered.contains("allow 192.0.2.0/24;"));
        assert!(
            !env.get_template("settings/proxy.jinja")
                .unwrap()
                .render(())
                .unwrap()
                .contains("invalid policy")
        );
    }
    #[test]
    fn settings_save_accepts_entware_prefix_and_rejects_temp_symlinks() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let physical = temp.path().join("usb/entware");
        fs::create_dir_all(&physical).unwrap();
        symlink("usb/entware", temp.path().join("mounted-opt")).unwrap();
        symlink("mounted-opt", temp.path().join("opt")).unwrap();
        let prefix = temp.path().join("opt");
        let mut config = crate::config::AppConfig::default();
        config.nginx.root_dir = prefix.join("etc/nginx");
        config.nginx.inputs_dir = prefix.join("etc/maestro/nginx");
        let temp_dir = prefix.join("var/tmp/nginx");
        let mut global = GlobalSettings::default();
        global.shared.insert(
            "temp_dir".into(),
            temp_dir.to_string_lossy().into_owned().into(),
        );
        let files = [(global_path(&config), encode_global(&global).unwrap())].into();
        FileTransaction::apply(&config, files).unwrap().commit();
        assert!(physical.join("var/tmp/nginx").is_dir());
        let original = fs::read(global_path(&config)).unwrap();

        // Trust the configured installation prefix, not links beneath it.
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, prefix.join("var/redirect")).unwrap();
        symlink(&outside, prefix.join("var/tmp/redirect")).unwrap();
        symlink(&outside, temp.path().join("external-link")).unwrap();
        for path in [
            prefix.join("var/redirect/nginx"),
            prefix.join("var/tmp/redirect"),
            temp.path().join("external-link/nginx"),
            prefix.join("var/../tmp/nginx"),
        ] {
            global.shared.insert(
                "temp_dir".into(),
                path.to_string_lossy().into_owned().into(),
            );
            let files = [(global_path(&config), encode_global(&global).unwrap())].into();
            assert!(
                FileTransaction::apply(&config, files).is_err(),
                "{}",
                path.display()
            );
            assert_eq!(fs::read(global_path(&config)).unwrap(), original);
        }
        assert!(!outside.join("nginx").exists());
    }

    #[test]
    fn file_transaction_restores_bytes_and_rejects_symlinks() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let mut config = crate::config::AppConfig::default();
        config.nginx.root_dir = temp.path().join("nginx");
        config.nginx.inputs_dir = temp.path().join("maestro/nginx");
        fs::create_dir_all(&config.nginx.root_dir).unwrap();
        let original = config.nginx.root_dir.join("original.conf");
        let added = config.nginx.root_dir.join("added.conf");
        fs::write(&original, "original bytes").unwrap();
        let files = [
            (original.clone(), "replacement".into()),
            (added.clone(), "new file".into()),
        ]
        .into_iter()
        .collect();
        let transaction = FileTransaction::apply(&config, files).unwrap();
        assert_eq!(fs::read_to_string(&original).unwrap(), "replacement");
        drop(transaction);
        assert_eq!(fs::read_to_string(&original).unwrap(), "original bytes");
        assert!(!added.exists());
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        std::fs::create_dir_all(config.nginx.inputs_dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &config.nginx.inputs_dir).unwrap();
        assert!(load_global(&config).is_ok());
        let external_file = temp.path().join("external.yaml");
        fs::write(&external_file, "untouched").unwrap();
        std::os::unix::fs::symlink(&external_file, outside.join("nginx.yaml")).unwrap();
        assert!(load_global(&config).is_err());
        let files = [(global_path(&config), "bad write".into())]
            .into_iter()
            .collect();
        assert!(FileTransaction::apply(&config, files).is_err());
        assert_eq!(fs::read(&external_file).unwrap(), b"untouched");
        assert!(
            fs::symlink_metadata(outside.join("nginx.yaml"))
                .unwrap()
                .is_symlink()
        );
    }
    #[test]
    fn deployment_globals_preserve_linux_runtime_options_and_ignore_retired_fallback() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let nginx_root = temp.path().join("nginx");
        std::fs::create_dir(&nginx_root).unwrap();
        let root = nginx_root.as_path();
        let mut config = crate::config::AppConfig {
            platform: crate::config::Platform::Linux,
            ..Default::default()
        };
        config.nginx.root_dir = root.into();
        config.nginx.inputs_dir = temp.path().join("maestro/nginx");
        config.nginx.config_path = root.join("nginx.conf");
        config.nginx.domain_upstream_map_path = root.join("conf.d/02_domain_upstream_map.conf");
        config.nginx.subdomain_upstream_map_path =
            root.join("conf.d/03_subdomain_upstream_map.conf");
        config.nginx.subfolder_upstream_map_path =
            root.join("conf.d/04_subfolder_upstream_map.conf");
        config.nginx.http_forwarder_path = root.join("conf.d/05-http-to-https.conf");
        fs::create_dir_all(&config.nginx.inputs_dir).unwrap();
        let input = global_path(&config);
        fs::write(&input, "{\n  \"global\": {\n    \"http_port\": 19080,\n    \"https_port\": 19443,\n    \"nginx_daemon\": false,\n    \"nginx_user\": \"\",\n    \"default_certificate_dir\": \"certs/example_test\"\n  }\n}\n").unwrap();
        let mut global = load_global(&config).unwrap();
        global.site_defaults = json!({"enable_streaming": false, "large_upload_max_body_size": "0", "routes": [{"path": "/events", "proxy_transport": "sse"}]}).as_object().unwrap().clone();
        global.allowed_ips = vec!["192.0.2.0/24".into()];
        global.free_subdomains = vec!["shared.example.test".into()];
        assert_eq!(global.shared["http_port"], 19080);
        assert_eq!(global.shared["nginx_daemon"], false);
        assert!(!global.shared.contains_key("default_certificate_dir"));
        assert_eq!(global_path(&config), input);
        let files = shared_files(&config, &global).unwrap();
        let main = &files[&config.nginx.config_path];
        assert!(main.contains("daemon off;"));
        assert_eq!(main.contains("user nobody;"), unsafe {
            libc::geteuid() == 0
        });
        for (directive, folder) in [
            ("client_body", "client-body"),
            ("proxy", "proxy"),
            ("fastcgi", "fastcgi"),
            ("uwsgi", "uwsgi"),
            ("scgi", "scgi"),
        ] {
            let temp_dir = global.shared["temp_dir"].as_str().unwrap();
            assert!(main.contains(&format!("{directive}_temp_path {temp_dir}/{folder};")));
        }
        FileTransaction::apply(&config, files).unwrap().commit();
        let saved: serde_yaml::Value =
            crate::config_yaml::decode(&fs::read_to_string(&input).unwrap()).unwrap();
        assert_eq!(saved["global"]["http_port"].as_i64(), Some(19080));
        let restored = load_global(&config).unwrap();
        assert_eq!(restored.shared, global.shared);
        assert_eq!(restored.site_defaults, global.site_defaults);
        assert_eq!(restored.allowed_ips, global.allowed_ips);
        assert_eq!(restored.free_subdomains, global.free_subdomains);
        // An explicit empty list in YAML overrides an older generated fragment.
        let mut saved: serde_yaml::Value = saved;
        saved["allowed_ips"] = serde_yaml::Value::Sequence(Vec::new());
        saved["global"]["http_port"] = serde_yaml::Value::Number(19081.into());
        fs::write(&input, serde_yaml::to_string(&saved).unwrap()).unwrap();
        let edited = load_global(&config).unwrap();
        assert!(edited.allowed_ips.is_empty());
        assert_eq!(edited.shared["http_port"], 19081);
        assert!(
            shared_files(&config, &restored).unwrap()[&config.nginx.config_path]
                .contains("daemon off;")
        );
        fs::remove_file(global_path(&config)).unwrap();
        fs::write(
            &input,
            "{\n  \"global\": {\n    \"default_certificate_dir\": \"../outside\"\n  }\n}\n",
        )
        .unwrap();
        assert!(
            !load_global(&config)
                .unwrap()
                .shared
                .contains_key("default_certificate_dir")
        );
        fs::remove_file(&input).unwrap();
        std::os::unix::fs::symlink(root.join("outside"), &input).unwrap();
        assert!(load_global(&config).is_err());
    }
    #[test]
    fn nginx_daemon_defaults_on_for_all_platforms_and_test_modes() {
        let temp = tempfile::tempdir().unwrap();
        let env = environment(&BTreeMap::new()).unwrap();
        let template = env.get_template("nginx.conf.jinja").unwrap();
        assert!(
            template
                .render(minijinja::value::Serde(Settings::new()))
                .unwrap()
                .contains("daemon on;")
        );
        for platform in [
            crate::config::Platform::Asuswrt,
            crate::config::Platform::Linux,
        ] {
            for test_mode in [false, true] {
                let mut config = crate::config::AppConfig {
                    platform,
                    test_mode,
                    ..Default::default()
                };
                config.nginx.inputs_dir = temp.path().join("inputs");
                let settings = load_global(&config).unwrap();
                assert_eq!(settings.shared["nginx_daemon"], true);
                for daemon in [true, false] {
                    let mut settings = settings.clone();
                    settings.shared.insert("nginx_daemon".into(), daemon.into());
                    let settings = with_path_defaults(settings, &config);
                    assert_eq!(settings.shared["nginx_daemon"], daemon);
                    let output = template
                        .render(minijinja::value::Serde(runtime_context(&settings, false)))
                        .unwrap();
                    assert!(output.contains(if daemon { "daemon on;" } else { "daemon off;" }));
                }
            }
        }
    }
    #[test]
    fn worker_user_depends_on_effective_root_privileges() {
        let env = environment(&BTreeMap::new()).unwrap();
        let template = env.get_template("nginx.conf.jinja").unwrap();
        for (user, expected) in [
            (None, "nobody"),
            (Some(""), "nobody"),
            (Some("www-data"), "www-data"),
        ] {
            let mut settings = GlobalSettings::default();
            if let Some(user) = user {
                settings.shared.insert("nginx_user".into(), user.into());
            }
            settings.validate().unwrap();
            for is_root in [false, true] {
                let output = template
                    .render(minijinja::value::Serde(runtime_context(&settings, is_root)))
                    .unwrap();
                let user_lines = output
                    .lines()
                    .filter(|line| line.starts_with("user "))
                    .collect::<Vec<_>>();
                if is_root {
                    assert_eq!(user_lines, vec![format!("user {expected};")]);
                } else {
                    assert!(user_lines.is_empty());
                }
            }
        }
    }
}
