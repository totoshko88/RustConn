//! Per-provider output markers for [`super::classify_cloud_auth`].
//!
//! Every marker is lowercase; the classifier lowercases the output tail first.

/// AWS CLI messages for an expired SSO, `aws login` or STS session.
pub(super) const AWS_MARKERS: &[&str] = &[
    "session has expired",
    "token has expired",
    "token is expired",
    "expiredtoken",
    "security token included in the request is expired",
    "error loading sso token",
    "reauthenticate",
    "aws sso login",
    "aws login",
];

/// AWS marker groups: every marker of a group must be present (whitespace removed).
///
/// `aws login` prints the `CreateOAuth2Token` refresh failure raw, without a
/// `reauthenticate` hint: `An error occurred (ValidationException) when calling
/// the CreateOAuth2Token operation: The provided authorization grant is invalid,
/// expired, revoked, or malformed` followed by `error: INVALID_REQUEST`. The bare
/// `ValidationException` or `INVALID_REQUEST` is not enough: the same type reports
/// any bad parameter, so the operation name and the grant wording must both appear.
pub(super) const AWS_ALL_MARKERS: &[&[&str]] = &[&["createoauth2token", "authorizationgrant"]];

/// AWS failures that a new sign-in cannot fix (whitespace removed).
///
/// The codes are the `OAuth2ErrorCode` values of the sign-in service model
/// (`signin/2023-01-01/service-2.json`) other than the token/grant ones, plus the
/// service's HTTP error shapes `TooManyRequestsError` and `InternalServerException`.
pub(super) const AWS_NEGATIVE_MARKERS: &[&str] = &[
    "server_error",
    "service_quota_exceeded",
    "error:conflict",
    "resource_not_found",
    "insufficient_permissions",
    "toomanyrequestserror",
    "internalserverexception",
];

/// AWS markers that mean the profile is an IAM Identity Center (SSO) profile.
pub(super) const AWS_SSO_MARKERS: &[&str] =
    &["aws sso login", "sso token", "sso session", "from sso"];

/// gcloud messages for a refresh token that is no longer accepted.
pub(super) const GCLOUD_MARKERS: &[&str] = &[
    "reauthentication required",
    "reauthentication failed",
    "problem refreshing your current auth tokens",
    "gcloud auth login",
    "invalid_grant",
];

/// Azure CLI messages; the `AADSTS` codes are Entra ID token-expiry errors.
pub(super) const AZURE_MARKERS: &[&str] = &[
    "az login",
    "aadsts700082",
    "aadsts70043",
    "aadsts50173",
    "aadsts50078",
    "aadsts50076",
    "refresh token has expired",
    "interactive authentication is needed",
];

/// OCI CLI messages for an expired session token profile.
pub(super) const OCI_MARKERS: &[&str] = &["oci session authenticate", "oci session refresh"];

/// cloudflared messages for an expired Access application token.
pub(super) const CLOUDFLARE_MARKERS: &[&str] = &["cloudflared access login", "token has expired"];

/// tsh messages for an expired user certificate.
pub(super) const TELEPORT_MARKERS: &[&str] = &[
    "tsh login",
    "cert has expired",
    "certificate has expired",
    "credentials have expired",
    "not logged in",
];

/// Boundary messages for an expired or missing auth token.
pub(super) const BOUNDARY_MARKERS: &[&str] = &[
    "boundary authenticate",
    "token is expired",
    "unauthenticated",
];

/// hoop messages for an expired gateway token.
pub(super) const HOOP_MARKERS: &[&str] = &["hoop login", "token expired", "token is expired"];
