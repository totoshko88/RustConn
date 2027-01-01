//! Browser sign-in offered when a Zero Trust CLI reports expired credentials.
//!
//! A cloud CLI whose cached token has run out fails the session with a message
//! such as `aws: [ERROR]: Your session has expired. Please reauthenticate using
//! 'aws login'.` Reconnecting cannot help until the user signs in again, so the
//! GUI offers the provider's own login command next to "Reconnect". This module
//! is the headless half: it recognises the message in the session's last output
//! lines and builds the login command from the connection's configuration.

mod markers;

use markers::{
    AWS_ALL_MARKERS, AWS_MARKERS, AWS_NEGATIVE_MARKERS, AWS_SSO_MARKERS, AZURE_MARKERS,
    BOUNDARY_MARKERS, CLOUDFLARE_MARKERS, GCLOUD_MARKERS, HOOP_MARKERS, OCI_MARKERS,
    TELEPORT_MARKERS,
};

use crate::models::{ZeroTrustConfig, ZeroTrustProviderConfig};
use crate::ssh_tunnel::format_argv_for_display;

/// Number of trailing terminal lines inspected for an expiry message.
///
/// The CLI prints the error as its last words before exiting, so a short tail
/// is enough, and it keeps a hint printed at the start of a long session from
/// producing a login button hours later.
const TAIL_LINES: usize = 15;

/// A provider login command that renews the credentials in a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLogin {
    provider_name: &'static str,
    program: &'static str,
    args: Vec<String>,
}

impl CloudLogin {
    /// Returns the short, untranslated provider name, e.g. `"AWS"`.
    #[must_use]
    pub const fn provider_name(&self) -> &'static str {
        self.provider_name
    }

    /// Returns the CLI program, e.g. `"aws"`.
    #[must_use]
    pub const fn program(&self) -> &'static str {
        self.program
    }

    /// Returns the arguments passed to [`Self::program`].
    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Returns the command line for display, e.g. `"aws sso login --profile dev"`.
    ///
    /// Arguments a shell would split or interpret are single-quoted, so the
    /// echoed line shows the argv that actually runs.
    #[must_use]
    pub fn command_line(&self) -> String {
        let argv: Vec<String> = std::iter::once(self.program.to_string())
            .chain(self.args.iter().cloned())
            .collect();
        format_argv_for_display(&argv)
    }

    /// Returns an argv that runs the login through `/bin/sh` without shell parsing.
    ///
    /// The shell only resolves the program on the child's `PATH` (which carries
    /// the sandboxed CLI directories); the program and every argument are passed
    /// as positional parameters, so a profile or cluster name taken from an
    /// imported connection can never be interpreted as shell syntax.
    #[must_use]
    pub fn spawn_argv(&self) -> Vec<String> {
        let mut argv = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "exec \"$0\" \"$@\"".to_string(),
            self.program.to_string(),
        ];
        argv.extend(self.args.iter().cloned());
        argv
    }
}

/// Why a session failed with respect to the provider's sign-in.
///
/// Only [`Self::NotLoggedIn`] and [`Self::Expired`] justify offering a login;
/// reconnecting cannot help in either case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailure {
    /// The CLI has no usable sign-in at all.
    NotLoggedIn,
    /// A sign-in exists but the provider no longer accepts it.
    Expired,
    /// Anything else: network, throttling, permissions, unrelated errors.
    Other,
}

/// The classification of a session's output, plus the login that fixes it.
///
/// It carries no CLI output, and its `Debug` form never prints any.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthVerdict {
    kind: AuthFailure,
    login: Option<CloudLogin>,
}

impl AuthVerdict {
    const OTHER: Self = Self {
        kind: AuthFailure::Other,
        login: None,
    };

    /// Returns the failure class.
    #[must_use]
    pub const fn kind(&self) -> AuthFailure {
        self.kind
    }

    /// Returns the login command, present exactly when the class is not `Other`.
    #[must_use]
    pub const fn login(&self) -> Option<&CloudLogin> {
        self.login.as_ref()
    }
}

impl std::fmt::Debug for AuthVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthVerdict")
            .field("kind", &self.kind)
            .field(
                "provider",
                &self.login.as_ref().map(CloudLogin::provider_name),
            )
            .finish()
    }
}

/// Markers that decide one provider's verdict.
struct Rules {
    /// Any one of these in the output tail means the sign-in is unusable.
    positive: &'static [&'static str],
    /// Subset of the sign-in failures that mean "not signed in" rather than "expired".
    not_logged_in: &'static [&'static str],
    /// Rules that need every marker of a group, matched with whitespace removed.
    positive_all: &'static [&'static [&'static str]],
    /// Any one of these (whitespace removed) means the failure is not a sign-in
    /// problem, even when a positive marker is present.
    negative: &'static [&'static str],
}

/// Returns the rules of a provider that has a separate login step.
const fn rules(provider: &ZeroTrustProviderConfig) -> Option<Rules> {
    let mut positive_all: &[&[&str]] = &[];
    let mut negative: &[&str] = &[];
    let (positive, not_logged_in): (&[&str], &[&str]) = match provider {
        ZeroTrustProviderConfig::AwsSsm(_) => {
            positive_all = AWS_ALL_MARKERS;
            negative = AWS_NEGATIVE_MARKERS;
            (AWS_MARKERS, &[])
        }
        ZeroTrustProviderConfig::GcpIap(_) => (GCLOUD_MARKERS, &[]),
        ZeroTrustProviderConfig::AzureBastion(_) | ZeroTrustProviderConfig::AzureSsh(_) => {
            (AZURE_MARKERS, &[])
        }
        ZeroTrustProviderConfig::OciBastion(_) => (OCI_MARKERS, &[]),
        ZeroTrustProviderConfig::CloudflareAccess(_) => (CLOUDFLARE_MARKERS, &[]),
        ZeroTrustProviderConfig::Teleport(_) => (TELEPORT_MARKERS, &["not logged in"]),
        ZeroTrustProviderConfig::Boundary(_) => (BOUNDARY_MARKERS, &[]),
        ZeroTrustProviderConfig::HoopDev(_) => (HOOP_MARKERS, &[]),
        // ponytail: a Generic command may wrap any CLI, and under Flatpak it runs
        // on the host, where a login would have to run too. Infer the CLI from
        // the template if users ask for it.
        ZeroTrustProviderConfig::TailscaleSsh(_) | ZeroTrustProviderConfig::Generic(_) => {
            return None;
        }
    };
    Some(Rules {
        positive,
        not_logged_in,
        positive_all,
        negative,
    })
}

/// Classifies the session output and builds the login that fixes it.
///
/// Only the last few lines of `output` are inspected. The result is
/// [`AuthFailure::Other`] without a login when no sign-in failure is
/// recognised, and for providers that have no separate login step: Tailscale
/// SSH runs its own browser check, and a Generic command's CLI is unknown.
/// The output is only compared against marker tables: never logged or stored.
#[must_use]
pub fn classify_cloud_auth(config: &ZeroTrustConfig, output: &str) -> AuthVerdict {
    let Some(rules) = rules(&config.provider_config) else {
        return AuthVerdict::OTHER;
    };
    let tail = output_tail(output);
    let seen = |markers: &[&str]| markers.iter().any(|m| tail.contains(m));
    // Terminal wrapping can split a message across lines, even inside a word,
    // so the grouped and negative markers are matched with whitespace removed.
    let squashed: String = tail.split_whitespace().collect();
    let squashed_has = |m: &&str| squashed.contains(m);
    if rules.negative.iter().any(squashed_has) {
        return AuthVerdict::OTHER;
    }
    let grouped = rules
        .positive_all
        .iter()
        .any(|group| group.iter().all(squashed_has));
    if !seen(rules.positive) && !grouped {
        return AuthVerdict::OTHER;
    }
    let kind = if seen(rules.not_logged_in) {
        AuthFailure::NotLoggedIn
    } else {
        AuthFailure::Expired
    };
    AuthVerdict {
        kind,
        login: Some(login_for(config, seen(AWS_SSO_MARKERS))),
    }
}

/// Returns the login command when the output shows the provider's credentials expired.
///
/// Thin wrapper over [`classify_cloud_auth`] for callers that only need the command.
#[must_use]
pub fn expired_credentials_login(config: &ZeroTrustConfig, output: &str) -> Option<CloudLogin> {
    classify_cloud_auth(config, output).login
}

/// Builds the provider's login command; `aws_sso` selects `aws sso login`.
fn login_for(config: &ZeroTrustConfig, aws_sso: bool) -> CloudLogin {
    match &config.provider_config {
        ZeroTrustProviderConfig::AwsSsm(cfg) => {
            let mut args = if aws_sso {
                vec!["sso".to_string(), "login".to_string()]
            } else {
                vec!["login".to_string()]
            };
            let profile = match cfg.profile.trim() {
                "" | "default" => custom_profile(&config.custom_args),
                profile => Some(profile),
            };
            if let Some(profile) = profile {
                args.push("--profile".to_string());
                args.push(profile.to_string());
            }
            login("AWS", "aws", args)
        }
        ZeroTrustProviderConfig::GcpIap(_) => login(
            "Google Cloud",
            "gcloud",
            vec!["auth".into(), "login".into()],
        ),
        ZeroTrustProviderConfig::AzureBastion(_) | ZeroTrustProviderConfig::AzureSsh(_) => {
            login("Azure", "az", vec!["login".into()])
        }
        ZeroTrustProviderConfig::OciBastion(_) => {
            login("OCI", "oci", vec!["session".into(), "authenticate".into()])
        }
        ZeroTrustProviderConfig::CloudflareAccess(cfg) => {
            let url = if cfg.hostname.contains("://") {
                cfg.hostname.clone()
            } else {
                format!("https://{}", cfg.hostname)
            };
            login(
                "Cloudflare",
                "cloudflared",
                vec!["access".into(), "login".into(), url],
            )
        }
        ZeroTrustProviderConfig::Teleport(cfg) => {
            let mut args = vec!["login".to_string()];
            // `tsh login [<cluster>]`: the proxy comes from the current tsh profile.
            // A value starting with `-` would be read as a tsh flag, not a cluster.
            if let Some(cluster) = cfg
                .cluster
                .as_deref()
                .filter(|c| !c.is_empty() && !c.starts_with('-'))
            {
                args.push(cluster.to_string());
            }
            login("Teleport", "tsh", args)
        }
        ZeroTrustProviderConfig::Boundary(cfg) => {
            let mut args = vec!["authenticate".to_string()];
            if let Some(addr) = cfg.addr.as_deref().filter(|a| !a.is_empty()) {
                args.push("-addr".to_string());
                args.push(addr.to_string());
            }
            login("Boundary", "boundary", args)
        }
        ZeroTrustProviderConfig::HoopDev(_) => login("Hoop.dev", "hoop", vec!["login".into()]),
        // `rules` returned None for these, so `classify_cloud_auth` never gets here.
        ZeroTrustProviderConfig::TailscaleSsh(_) | ZeroTrustProviderConfig::Generic(_) => {
            login("", "", Vec::new())
        }
    }
}

fn login(provider_name: &'static str, program: &'static str, args: Vec<String>) -> CloudLogin {
    CloudLogin {
        provider_name,
        program,
        args,
    }
}

/// Lowercased last [`TAIL_LINES`] non-empty lines of `output`.
pub(super) fn output_tail(output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    let start = lines.len().saturating_sub(TAIL_LINES);
    lines[start..].join("\n").to_lowercase()
}

/// The `--profile` value among the connection's custom arguments, if any.
fn custom_profile(custom_args: &[String]) -> Option<&str> {
    let mut iter = custom_args.iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--profile=") {
            return Some(value).filter(|v| !v.is_empty());
        }
        if arg == "--profile" {
            return iter.next().map(String::as_str).filter(|v| !v.is_empty());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        AwsSsmConfig, BoundaryConfig, CloudflareAccessConfig, GcpIapConfig, GenericZeroTrustConfig,
        TailscaleSshConfig, TeleportConfig, ZeroTrustProvider,
    };

    fn config(
        provider: ZeroTrustProvider,
        provider_config: ZeroTrustProviderConfig,
    ) -> ZeroTrustConfig {
        ZeroTrustConfig {
            provider,
            provider_config,
            custom_args: Vec::new(),
        }
    }

    fn aws(profile: &str) -> ZeroTrustConfig {
        config(
            ZeroTrustProvider::AwsSsm,
            ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: "i-0b5e04edcf7719d27".into(),
                profile: profile.into(),
                region: Some("eu-west-1".into()),
            }),
        )
    }

    const AWS_LOGIN_EXPIRED: &str = "🔗 Connecting via AWS Session Manager to i-0b5e04edcf7719d27...\n\
        ⚡ Executing: aws ssm start-session --target i-0b5e04edcf7719d27 --region eu-west-1\n\n\n\
        aws: [ERROR]: Your session has expired. Please reauthenticate using 'aws login'.\n";

    #[test]
    fn aws_login_session_expired_offers_aws_login() {
        let login = expired_credentials_login(&aws("default"), AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(login.provider_name(), "AWS");
        assert_eq!(login.command_line(), "aws login");
    }

    #[test]
    fn aws_sso_token_expired_offers_sso_login_with_profile() {
        let output = "Error when retrieving token from sso: Token has expired and refresh failed";
        let login = expired_credentials_login(&aws("dev"), output).unwrap();
        assert_eq!(login.command_line(), "aws sso login --profile dev");
    }

    #[test]
    fn aws_profile_is_taken_from_custom_args() {
        let mut cfg = aws("default");
        cfg.custom_args = vec!["--profile".into(), "prod".into()];
        let login = expired_credentials_login(&cfg, AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(login.command_line(), "aws login --profile prod");

        cfg.custom_args = vec!["--profile=stage".into()];
        let login = expired_credentials_login(&cfg, AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(login.command_line(), "aws login --profile stage");
    }

    #[test]
    fn unrelated_failure_offers_nothing() {
        let output =
            "An error occurred (TargetNotConnected) when calling the StartSession operation";
        assert_eq!(expired_credentials_login(&aws("default"), output), None);
    }

    #[test]
    fn marker_outside_tail_is_ignored() {
        let filler: Vec<String> = (0..TAIL_LINES).map(|i| format!("line {i}")).collect();
        let output = format!("hint: run aws login if needed\n{}\n", filler.join("\n"));
        assert_eq!(expired_credentials_login(&aws("default"), &output), None);
    }

    #[test]
    fn gcloud_reauth_offers_auth_login() {
        let cfg = config(
            ZeroTrustProvider::GcpIap,
            ZeroTrustProviderConfig::GcpIap(GcpIapConfig::default()),
        );
        let output = "ERROR: (gcloud.compute.ssh) There was a problem refreshing your current \
                      auth tokens: Reauthentication required.";
        let login = expired_credentials_login(&cfg, output).unwrap();
        assert_eq!(login.command_line(), "gcloud auth login");
    }

    #[test]
    fn azure_expired_refresh_token_offers_az_login() {
        let cfg = config(
            ZeroTrustProvider::AzureSsh,
            ZeroTrustProviderConfig::AzureSsh(crate::models::AzureSshConfig::default()),
        );
        let output = "AADSTS700082: The refresh token has expired due to inactivity.\n\
                      Please run 'az login' to setup account.";
        let login = expired_credentials_login(&cfg, output).unwrap();
        assert_eq!(login.command_line(), "az login");
    }

    #[test]
    fn teleport_login_includes_cluster() {
        let cfg = config(
            ZeroTrustProvider::Teleport,
            ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: "node".into(),
                username: None,
                cluster: Some("leaf".into()),
            }),
        );
        let output = "ERROR: ssh: cert has expired";
        let login = expired_credentials_login(&cfg, output).unwrap();
        assert_eq!(login.command_line(), "tsh login leaf");
    }

    #[test]
    fn boundary_login_includes_addr() {
        let cfg = config(
            ZeroTrustProvider::Boundary,
            ZeroTrustProviderConfig::Boundary(BoundaryConfig {
                target: "ttcp_1".into(),
                addr: Some("https://boundary.example.com".into()),
            }),
        );
        let output = "Error from controller when performing authorize-session: Unauthenticated";
        let login = expired_credentials_login(&cfg, output).unwrap();
        assert_eq!(
            login.command_line(),
            "boundary authenticate -addr https://boundary.example.com"
        );
    }

    #[test]
    fn cloudflare_login_targets_application_url() {
        let cfg = config(
            ZeroTrustProvider::CloudflareAccess,
            ZeroTrustProviderConfig::CloudflareAccess(CloudflareAccessConfig {
                hostname: "ssh.example.com".into(),
                username: None,
            }),
        );
        let login = expired_credentials_login(&cfg, "token has expired").unwrap();
        assert_eq!(
            login.command_line(),
            "cloudflared access login https://ssh.example.com"
        );
    }

    #[test]
    fn providers_without_login_step_offer_nothing() {
        let tailscale = config(
            ZeroTrustProvider::TailscaleSsh,
            ZeroTrustProviderConfig::TailscaleSsh(TailscaleSshConfig::default()),
        );
        let generic = config(
            ZeroTrustProvider::Generic,
            ZeroTrustProviderConfig::Generic(GenericZeroTrustConfig {
                command_template: "aws ssm start-session --target i-1".into(),
                keep_shell_open: false,
            }),
        );
        assert_eq!(
            expired_credentials_login(&tailscale, AWS_LOGIN_EXPIRED),
            None
        );
        assert_eq!(expired_credentials_login(&generic, AWS_LOGIN_EXPIRED), None);
    }

    #[test]
    fn an_empty_aws_profile_is_not_passed_as_an_empty_value() {
        let login = expired_credentials_login(&aws(""), AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(login.command_line(), "aws login");
        assert!(!login.args().iter().any(|a| a == "--profile"));
    }

    #[test]
    fn oci_expired_session_offers_session_authenticate() {
        let cfg = config(
            ZeroTrustProvider::OciBastion,
            ZeroTrustProviderConfig::OciBastion(crate::models::OciBastionConfig::default()),
        );
        let output = "ERROR: This CLI session has expired, so it cannot currently be used to \
                      run commands. Refresh with: oci session refresh";
        let login = expired_credentials_login(&cfg, output).unwrap();
        assert_eq!(login.command_line(), "oci session authenticate");
    }

    #[test]
    fn hoop_expired_token_offers_hoop_login() {
        let cfg = config(
            ZeroTrustProvider::HoopDev,
            ZeroTrustProviderConfig::HoopDev(crate::models::HoopDevConfig {
                connection_name: "db".into(),
                gateway_url: None,
                grpc_url: None,
            }),
        );
        let login =
            expired_credentials_login(&cfg, "error: token expired, run hoop login").unwrap();
        assert_eq!(login.command_line(), "hoop login");
    }

    #[test]
    fn a_teleport_cluster_that_looks_like_a_flag_is_left_out() {
        let cfg = config(
            ZeroTrustProvider::Teleport,
            ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: "node".into(),
                username: None,
                cluster: Some("--proxy=evil.example.com".into()),
            }),
        );
        let login = expired_credentials_login(&cfg, "ERROR: ssh: cert has expired").unwrap();
        assert_eq!(login.command_line(), "tsh login");
    }

    #[test]
    fn the_displayed_command_line_quotes_what_a_shell_would_split() {
        let login = expired_credentials_login(&aws("x; rm -rf ~"), AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(login.command_line(), "aws login --profile 'x; rm -rf ~'");
    }

    #[test]
    fn spawn_argv_passes_values_as_positional_parameters() {
        let login = expired_credentials_login(&aws("x; rm -rf ~"), AWS_LOGIN_EXPIRED).unwrap();
        assert_eq!(
            login.spawn_argv(),
            vec![
                "/bin/sh",
                "-c",
                "exec \"$0\" \"$@\"",
                "aws",
                "login",
                "--profile",
                "x; rm -rf ~",
            ]
        );
    }

    #[test]
    fn classify_reports_kind_and_login() {
        let verdict = classify_cloud_auth(&aws("default"), AWS_LOGIN_EXPIRED);
        assert_eq!(verdict.kind(), AuthFailure::Expired);
        assert_eq!(verdict.login().unwrap().command_line(), "aws login");

        let other = classify_cloud_auth(&aws("default"), "connection reset by peer");
        assert_eq!(other.kind(), AuthFailure::Other);
        assert!(other.login().is_none());
    }

    #[test]
    fn teleport_not_logged_in_is_not_logged_in() {
        let cfg = config(
            ZeroTrustProvider::Teleport,
            ZeroTrustProviderConfig::Teleport(TeleportConfig::default()),
        );
        let verdict = classify_cloud_auth(&cfg, "ERROR: Not logged in");
        assert_eq!(verdict.kind(), AuthFailure::NotLoggedIn);
    }

    #[test]
    fn verdict_debug_never_prints_output() {
        let verdict = classify_cloud_auth(&aws("default"), AWS_LOGIN_EXPIRED);
        let shown = format!("{verdict:?}");
        assert!(shown.contains("Expired") && shown.contains("AWS"));
        assert!(!shown.contains("i-0b5e04edcf7719d27") && !shown.contains("reauthenticate"));
    }

    const OWNER_OUTPUT: &str = "aws: [ERROR]: An error occurred (ValidationException) when calling the CreateOAuth2Token operation: The provided authorization grant is invalid, expired, revoked, or malformed\n\nerror: INVALID_REQUEST\n";

    #[test]
    fn aws_create_oauth2_token_grant_error_offers_aws_login() {
        let verdict = classify_cloud_auth(&aws("default"), OWNER_OUTPUT);
        assert_eq!(verdict.kind(), AuthFailure::Expired);
        assert_eq!(verdict.login().unwrap().command_line(), "aws login");
        let verdict = classify_cloud_auth(&aws("dev"), OWNER_OUTPUT);
        assert_eq!(
            verdict.login().unwrap().command_line(),
            "aws login --profile dev"
        );
    }

    #[test]
    fn aws_grant_error_survives_wrapping_and_blank_lines() {
        let wrapped = [
            "aws: [ERROR]: An error occurred (ValidationException) when calling the\nCreateOAuth2Token operation: The provided authorization\ngrant is invalid, expired, revoked, or malformed\n\nerror: INVALID_REQUEST",
            "aws: [ERROR]: An error occurred (ValidationException) when calling the CreateOAuth2T\noken operation: The provided authorization gr\n\n\nant is invalid, expired,\nrevoked, or malformed\n\nerror: INVALID_REQUEST",
            "THE PROVIDED AUTHORIZATION GRANT IS INVALID (CREATEOAUTH2TOKEN)",
        ];
        for output in wrapped {
            let verdict = classify_cloud_auth(&aws("default"), output);
            assert_eq!(verdict.kind(), AuthFailure::Expired, "{output}");
        }
    }

    #[test]
    fn aws_service_errors_do_not_offer_a_login() {
        for code in [
            "error: server_error",
            "error: SERVICE_QUOTA_EXCEEDED",
            "error: CONFLICT",
            "error: RESOURCE_NOT_FOUND",
            "error: INSUFFICIENT_PERMISSIONS",
            "TooManyRequestsError",
            "InternalServerException",
        ] {
            let output = format!(
                "An error occurred when calling the CreateOAuth2Token operation: the authorization grant failed\n{code}\n"
            );
            let verdict = classify_cloud_auth(&aws("default"), &output);
            assert_eq!(verdict.kind(), AuthFailure::Other, "{code}");
        }
    }

    #[test]
    fn aws_invalid_request_without_grant_wording_is_other() {
        let output = "aws: [ERROR]: An error occurred (ValidationException) when calling the CreateOAuth2Token operation: invalid code verifier\nerror: INVALID_REQUEST\n";
        assert_eq!(
            classify_cloud_auth(&aws("default"), output).kind(),
            AuthFailure::Other
        );
        let output = "An error occurred (ValidationException) when calling the StartSession operation: Invalid target\nerror: INVALID_REQUEST";
        assert_eq!(
            classify_cloud_auth(&aws("default"), output).kind(),
            AuthFailure::Other
        );
    }

    #[test]
    fn output_without_any_marker_is_other() {
        let samples = [
            "",
            "\n\n",
            "Connection timed out",
            "An error occurred (AccessDeniedException) when calling the StartSession operation",
            "createoauth2token",
            "authorization grant",
            "error: INVALID_REQUEST",
            "ValidationException",
        ];
        let configs = [aws("default"), aws("dev")];
        for cfg in &configs {
            for output in samples {
                let verdict = classify_cloud_auth(cfg, output);
                assert_eq!(verdict.kind(), AuthFailure::Other, "{output:?}");
                assert!(verdict.login().is_none());
            }
        }
    }
}
