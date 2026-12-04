//! Git hosting platforms (GitHub, GitLab) through their REST APIs. Only
//! reads for now: nothing is ever written without an explicit user action.

pub mod cli;
pub mod remote;

use serde_json::Value;

use crate::config::Platform;

/// Pull or merge requests listed by the check; more are reported as "100+".
const PAGE_SIZE: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostingError {
    #[error("GET {url} : {status} {message}{hint}")]
    Status {
        url: String,
        status: u16,
        message: String,
        hint: &'static str,
    },
    #[error("GET {url} : {message}")]
    Network { url: String, message: String },
    #[error("GET {url} : réponse inattendue ({message})")]
    Answer { url: String, message: String },
}

/// Outcome of a successful connection test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCheck {
    /// The repository's full name, as the platform writes it.
    pub name: String,
    pub open_requests: usize,
    /// True when there are more open requests than one page.
    pub more: bool,
}

/// Base URL of the REST API for `host`, which may carry a scheme (an
/// instance served over plain HTTP, or a test server).
pub fn api_base(platform: Platform, host: &str) -> String {
    let base = if host.contains("://") {
        host.trim_end_matches('/').to_string()
    } else if platform == Platform::GitHub && host == "github.com" {
        return "https://api.github.com".into();
    } else {
        format!("https://{host}")
    };
    match platform {
        Platform::GitHub => format!("{base}/api/v3"),
        Platform::GitLab => format!("{base}/api/v4"),
    }
}

/// Reads the repository and counts its open pull or merge requests: the
/// connection test of the hosting screen.
pub fn check_repository(
    platform: Platform,
    api: &str,
    repository: &str,
    token: &str,
) -> Result<RepoCheck, HostingError> {
    let client = Client::new(token);
    match platform {
        Platform::GitHub => {
            let url = format!("{api}/repos/{repository}");
            let (repo, _) = client.get(&url)?;
            let name = field(&repo, "full_name", &url)?;
            let url = format!("{api}/repos/{repository}/pulls?state=open&per_page={PAGE_SIZE}");
            let (pulls, _) = client.get(&url)?;
            let count = array_len(&pulls, &url)?;
            Ok(RepoCheck {
                name,
                open_requests: count,
                more: count >= PAGE_SIZE,
            })
        }
        Platform::GitLab => {
            let path = repository.replace('/', "%2F");
            let url = format!("{api}/projects/{path}");
            let (project, _) = client.get(&url)?;
            let name = field(&project, "path_with_namespace", &url)?;
            let url =
                format!("{api}/projects/{path}/merge_requests?state=opened&per_page={PAGE_SIZE}");
            let (requests, total) = client.get(&url)?;
            let count = total.unwrap_or(array_len(&requests, &url)?);
            Ok(RepoCheck {
                name,
                open_requests: count,
                more: total.is_none() && count >= PAGE_SIZE,
            })
        }
    }
}

struct Client {
    agent: ureq::Agent,
    token: String,
}

impl Client {
    fn new(token: &str) -> Self {
        Self {
            agent: crate::http::agent(),
            token: token.to_string(),
        }
    }

    /// The JSON body, and GitLab's `X-Total` header when present.
    fn get(&self, url: &str) -> Result<(Value, Option<usize>), HostingError> {
        let network = |e: ureq::Error| HostingError::Network {
            url: url.to_string(),
            message: e.to_string(),
        };
        let mut response = self
            .agent
            .get(url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/json")
            .call()
            .map_err(network)?;
        let status = response.status().as_u16();
        let total = response
            .headers()
            .get("x-total")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let body: Option<Value> = response.body_mut().read_json().ok();
        if status >= 400 {
            let message = body
                .as_ref()
                .and_then(|b| b.get("message").or_else(|| b.get("error")))
                .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_string))
                .unwrap_or_default();
            let hint = match status {
                401 => " (jeton invalide ou expiré)",
                403 => " (le jeton n'a pas les droits de lecture)",
                404 => " (dépôt introuvable, ou le jeton n'y a pas accès)",
                _ => "",
            };
            return Err(HostingError::Status {
                url: url.to_string(),
                status,
                message,
                hint,
            });
        }
        let body = body.ok_or_else(|| HostingError::Answer {
            url: url.to_string(),
            message: "pas du JSON".into(),
        })?;
        Ok((body, total))
    }
}

fn field(value: &Value, name: &str, url: &str) -> Result<String, HostingError> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| HostingError::Answer {
            url: url.to_string(),
            message: format!("champ {name} absent"),
        })
}

fn array_len(value: &Value, url: &str) -> Result<usize, HostingError> {
    value
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| HostingError::Answer {
            url: url.to_string(),
            message: "liste attendue".into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TOKEN: &str = "test-token";

    async fn check(
        platform: Platform,
        server: &MockServer,
        repository: &str,
    ) -> Result<RepoCheck, HostingError> {
        let api = api_base(platform, &server.uri());
        let repository = repository.to_string();
        tokio::task::spawn_blocking(move || check_repository(platform, &api, &repository, TOKEN))
            .await
            .unwrap()
    }

    #[test]
    fn api_urls() {
        assert_eq!(
            api_base(Platform::GitHub, "github.com"),
            "https://api.github.com"
        );
        assert_eq!(
            api_base(Platform::GitHub, "github.example.org"),
            "https://github.example.org/api/v3"
        );
        assert_eq!(
            api_base(Platform::GitLab, "gitlab.com"),
            "https://gitlab.com/api/v4"
        );
        assert_eq!(
            api_base(Platform::GitLab, "http://127.0.0.1:8080/"),
            "http://127.0.0.1:8080/api/v4"
        );
    }

    #[tokio::test]
    async fn github_repository_and_open_pull_requests() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/repos/acme/zenon"))
            .and(header("Authorization", "Bearer test-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"full_name": "acme/zenon"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/repos/acme/zenon/pulls"))
            .and(query_param("state", "open"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{}, {}])))
            .mount(&server)
            .await;
        let checked = check(Platform::GitHub, &server, "acme/zenon")
            .await
            .unwrap();
        assert_eq!(
            checked,
            RepoCheck {
                name: "acme/zenon".into(),
                open_requests: 2,
                more: false
            }
        );
    }

    #[tokio::test]
    async fn gitlab_project_with_subgroups_and_total_header() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/team%2Fsub%2Fapp"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"path_with_namespace": "team/sub/app"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/team%2Fsub%2Fapp/merge_requests"))
            .and(query_param("state", "opened"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("X-Total", "250")
                    .set_body_json(serde_json::json!([{}])),
            )
            .mount(&server)
            .await;
        let checked = check(Platform::GitLab, &server, "team/sub/app")
            .await
            .unwrap();
        assert_eq!(checked.name, "team/sub/app");
        assert_eq!(checked.open_requests, 250);
        assert!(!checked.more);
    }

    #[tokio::test]
    async fn invalid_credentials_report_the_service_message() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(serde_json::json!({"message": "Bad credentials"})),
            )
            .mount(&server)
            .await;
        let error = check(Platform::GitHub, &server, "acme/zenon")
            .await
            .unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains(
                "/api/v3/repos/acme/zenon : 401 Bad credentials (jeton invalide ou expiré)"
            ),
            "{text}"
        );
        assert!(!text.contains(TOKEN));
    }

    #[tokio::test]
    async fn missing_repository_and_unreachable_server() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_json(serde_json::json!({"message": "404 Project Not Found"})),
            )
            .mount(&server)
            .await;
        let error = check(Platform::GitLab, &server, "team/app")
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("404 404 Project Not Found (dépôt introuvable"),
            "{error}"
        );

        // wiremock reuses dropped servers: take a port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let api = api_base(Platform::GitLab, &format!("http://127.0.0.1:{port}"));
        let error = tokio::task::spawn_blocking(move || {
            check_repository(Platform::GitLab, &api, "team/app", TOKEN)
        })
        .await
        .unwrap()
        .unwrap_err();
        assert!(matches!(error, HostingError::Network { .. }), "{error}");
    }
}
