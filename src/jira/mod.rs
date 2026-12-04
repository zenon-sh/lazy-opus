//! Jira Cloud REST API (e-mail + API token). Only reads for now: nothing is
//! ever written to Jira without an explicit user action.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::config::StatusCategory;
use crate::statuses::WorkflowStatus;

/// Projects asked per page of `project/search`.
const PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JiraError {
    #[error("{method} {url} : {status}{message}{hint}")]
    Status {
        method: &'static str,
        url: String,
        status: u16,
        message: String,
        hint: &'static str,
    },
    #[error("{method} {url} : {message}")]
    Network {
        method: &'static str,
        url: String,
        message: String,
    },
    #[error("{url} : réponse inattendue ({message})")]
    Answer { url: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraProject {
    pub key: String,
    pub name: String,
}

/// Outcome of a successful connection test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// The account's display name.
    pub account: String,
    /// The projects the account can browse, sorted by key.
    pub projects: Vec<JiraProject>,
}

/// `example.atlassian.net`, `https://example.atlassian.net/jira/…` →
/// `https://example.atlassian.net`. `None` when no host is left.
pub fn normalize_site(input: &str) -> Option<String> {
    let input = input.trim();
    let (scheme, rest) = input.split_once("://").unwrap_or(("https", input));
    let host = rest.split('/').next()?.to_lowercase();
    if host.is_empty() || host.contains(' ') {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

/// Host of a normalized site, for the credential store entry name.
pub fn site_host(site: &str) -> &str {
    site.split_once("://").map_or(site, |(_, host)| host)
}

pub fn default_jql(project_key: &str) -> String {
    format!("project = {project_key} AND assignee = currentUser() AND statusCategory != Done")
}

pub struct Client {
    agent: ureq::Agent,
    site: String,
    authorization: String,
}

impl Client {
    pub fn new(site: &str, email: &str, token: &str) -> Self {
        Self {
            agent: crate::http::agent(),
            site: site.trim_end_matches('/').to_string(),
            authorization: format!("Basic {}", STANDARD.encode(format!("{email}:{token}"))),
        }
    }

    /// Checks the credentials, then lists the projects the account can browse.
    pub fn connect(&self) -> Result<Connection, JiraError> {
        let url = format!("{}/rest/api/3/myself", self.site);
        let myself = self.get(&url)?;
        let account = text(&myself, "displayName", &url)?;
        let mut projects = Vec::new();
        loop {
            let url = format!(
                "{}/rest/api/3/project/search?startAt={}&maxResults={PAGE_SIZE}",
                self.site,
                projects.len()
            );
            let page = self.get(&url)?;
            let values = page
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| answer(&url, "liste values absente"))?;
            for project in values {
                projects.push(JiraProject {
                    key: text(project, "key", &url)?,
                    name: text(project, "name", &url)?,
                });
            }
            let last = page.get("isLast").and_then(Value::as_bool).unwrap_or(true);
            if last || values.is_empty() {
                break;
            }
        }
        projects.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(Connection { account, projects })
    }

    /// Number of tickets matched by `jql`.
    pub fn count(&self, jql: &str) -> Result<u64, JiraError> {
        let url = format!("{}/rest/api/3/search/approximate-count", self.site);
        let network = |e: ureq::Error| JiraError::Network {
            method: "POST",
            url: url.clone(),
            message: e.to_string(),
        };
        let response = self
            .agent
            .post(&url)
            .header("Authorization", &self.authorization)
            .header("Accept", "application/json")
            .send_json(json!({ "jql": jql }))
            .map_err(network)?;
        let body = read(response, "POST", &url)?;
        body.get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| answer(&url, "champ count absent"))
    }

    /// Statuses of the project's workflows, each once, in the order Jira
    /// gives them (issue types share most of their statuses).
    pub fn statuses(&self, project_key: &str) -> Result<Vec<WorkflowStatus>, JiraError> {
        let url = format!("{}/rest/api/3/project/{project_key}/statuses", self.site);
        let issue_types = self.get(&url)?;
        let issue_types = issue_types
            .as_array()
            .ok_or_else(|| answer(&url, "liste des types de tickets absente"))?;
        let mut found: Vec<WorkflowStatus> = Vec::new();
        for issue_type in issue_types {
            let statuses = issue_type
                .get("statuses")
                .and_then(Value::as_array)
                .ok_or_else(|| answer(&url, "liste statuses absente"))?;
            for status in statuses {
                let id = text(status, "id", &url)?;
                if found.iter().any(|f| f.id == id) {
                    continue;
                }
                let category = status
                    .get("statusCategory")
                    .and_then(|c| c.get("key"))
                    .and_then(Value::as_str);
                found.push(WorkflowStatus {
                    id,
                    name: text(status, "name", &url)?,
                    category: match category {
                        Some("new" | "undefined") => StatusCategory::Todo,
                        Some("done") => StatusCategory::Done,
                        _ => StatusCategory::InProgress,
                    },
                });
            }
        }
        Ok(found)
    }

    fn get(&self, url: &str) -> Result<Value, JiraError> {
        let response = self
            .agent
            .get(url)
            .header("Authorization", &self.authorization)
            .header("Accept", "application/json")
            .call()
            .map_err(|e| JiraError::Network {
                method: "GET",
                url: url.to_string(),
                message: e.to_string(),
            })?;
        read(response, "GET", url)
    }
}

/// The JSON body, or the error Jira gave.
fn read(
    mut response: ureq::http::Response<ureq::Body>,
    method: &'static str,
    url: &str,
) -> Result<Value, JiraError> {
    let status = response.status().as_u16();
    let body: Option<Value> = response.body_mut().read_json().ok();
    if status >= 400 {
        return Err(JiraError::Status {
            method,
            url: url.to_string(),
            status,
            // Starts with a space when not empty.
            message: body
                .as_ref()
                .map(error_message)
                .filter(|m| !m.is_empty())
                .map(|m| format!(" {m}"))
                .unwrap_or_default(),
            hint: match status {
                401 => " (e-mail ou jeton d'API invalide)",
                403 => " (le compte n'a pas accès)",
                404 => " (site Jira introuvable)",
                _ => "",
            },
        });
    }
    body.ok_or_else(|| answer(url, "pas du JSON"))
}

/// Jira's `errorMessages` and field `errors`, joined.
fn error_message(body: &Value) -> String {
    let mut messages: Vec<String> = body
        .get("errorMessages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if let Some(errors) = body.get("errors").and_then(Value::as_object) {
        messages.extend(
            errors
                .values()
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
    }
    if let Some(message) = body.get("message").and_then(Value::as_str) {
        messages.push(message.to_string());
    }
    messages.join(" ; ")
}

fn text(value: &Value, name: &str, url: &str) -> Result<String, JiraError> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| answer(url, &format!("champ {name} absent")))
}

fn answer(url: &str, message: &str) -> JiraError {
    JiraError::Answer {
        url: url.to_string(),
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const AUTH: &str = "Basic ZGV2QGV4YW1wbGUuY29tOnRlc3QtdG9rZW4=";

    async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(f).await.unwrap()
    }

    fn client(server: &MockServer) -> Client {
        Client::new(&server.uri(), "dev@example.com", "test-token")
    }

    #[test]
    fn sites_are_normalized() {
        let site = Some("https://example.atlassian.net".to_string());
        assert_eq!(normalize_site("example.atlassian.net"), site);
        assert_eq!(
            normalize_site(" https://Example.atlassian.net/jira/software "),
            site
        );
        assert_eq!(
            normalize_site("http://localhost:8080/"),
            Some("http://localhost:8080".into())
        );
        assert_eq!(normalize_site(""), None);
        assert_eq!(
            site_host("https://example.atlassian.net"),
            "example.atlassian.net"
        );
        assert_eq!(
            default_jql("ZEN"),
            "project = ZEN AND assignee = currentUser() AND statusCategory != Done"
        );
    }

    #[tokio::test]
    async fn connect_reads_the_account_and_every_project_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/myself"))
            .and(header("Authorization", AUTH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"displayName": "Dev"})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/project/search"))
            .and(query_param("startAt", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": [{"key": "ZEN", "name": "Zénon"}],
                "isLast": false
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/project/search"))
            .and(query_param("startAt", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": [{"key": "ABC", "name": "Alpha"}],
                "isLast": true
            })))
            .mount(&server)
            .await;
        let client = client(&server);
        let connection = blocking(move || client.connect()).await.unwrap();
        assert_eq!(connection.account, "Dev");
        let keys: Vec<&str> = connection.projects.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["ABC", "ZEN"]);
    }

    #[tokio::test]
    async fn invalid_credentials_are_reported() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Unauthorized"))
            .mount(&server)
            .await;
        let client = client(&server);
        let error = blocking(move || client.connect()).await.unwrap_err();
        let text = error.to_string();
        assert!(
            text.ends_with("/rest/api/3/myself : 401 (e-mail ou jeton d'API invalide)"),
            "{text}"
        );
        assert!(!text.contains("test-token"));
    }

    #[tokio::test]
    async fn count_sends_the_jql_and_reports_its_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/search/approximate-count"))
            .and(body_json(json!({"jql": "project = ZEN"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"count": 12})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/search/approximate-count"))
            .and(body_json(json!({"jql": "projet = ZEN"})))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "errorMessages": ["Le champ « projet » n'existe pas."],
                "errors": {}
            })))
            .mount(&server)
            .await;
        let ok = client(&server);
        assert_eq!(blocking(move || ok.count("project = ZEN")).await, Ok(12));
        let bad = client(&server);
        let error = blocking(move || bad.count("projet = ZEN"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("400 Le champ « projet » n'existe pas."),
            "{error}"
        );
    }
    #[tokio::test]
    async fn statuses_are_read_once_across_issue_types() {
        let server = MockServer::start().await;
        let status = |id: &str, name: &str, category: &str| json!({"id": id, "name": name, "statusCategory": {"key": category}});
        Mock::given(method("GET"))
            .and(path("/rest/api/3/project/WIDGET/statuses"))
            .and(header("Authorization", AUTH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"name": "Story", "statuses": [
                    status("1", "To Do", "new"),
                    status("3", "In Progress", "indeterminate"),
                    status("10", "Done", "done"),
                ]},
                {"name": "Bug", "statuses": [
                    status("1", "To Do", "new"),
                    status("4", "Blocked", "indeterminate"),
                ]},
            ])))
            .mount(&server)
            .await;
        let ok = client(&server);
        let statuses = blocking(move || ok.statuses("WIDGET")).await.unwrap();
        let found: Vec<(&str, &str, StatusCategory)> = statuses
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str(), s.category))
            .collect();
        assert_eq!(
            found,
            [
                ("1", "To Do", StatusCategory::Todo),
                ("3", "In Progress", StatusCategory::InProgress),
                ("10", "Done", StatusCategory::Done),
                ("4", "Blocked", StatusCategory::InProgress),
            ]
        );
        let missing = client(&server);
        let error = blocking(move || missing.statuses("NOPE"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("/rest/api/3/project/NOPE/statuses : 404"),
            "{error}"
        );
    }
}
