use std::fmt;
use std::str::FromStr;

use camel_api::CamelError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminOperation {
    CreateUser,
    DeleteUser,
    GetUser,
    CreateRole,
    AssignRole,
    CreateClient,
    CreateRealm,
}

impl FromStr for AdminOperation {
    type Err = CamelError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "createUser" => Ok(Self::CreateUser),
            "deleteUser" => Ok(Self::DeleteUser),
            "getUser" => Ok(Self::GetUser),
            "createRole" => Ok(Self::CreateRole),
            "assignRole" => Ok(Self::AssignRole),
            "createClient" => Ok(Self::CreateClient),
            "createRealm" => Ok(Self::CreateRealm),
            other => Err(CamelError::InvalidUri(format!(
                "unknown keycloak admin operation: '{other}'"
            ))),
        }
    }
}

impl AdminOperation {
    pub fn http_method(&self) -> &str {
        match self {
            Self::CreateUser | Self::CreateRole | Self::CreateClient | Self::CreateRealm => "POST",
            Self::DeleteUser => "DELETE",
            Self::GetUser => "GET",
            Self::AssignRole => "POST",
        }
    }

    pub fn build_path(&self, realm: &str, user_id: Option<&str>) -> Result<String, CamelError> {
        if !matches!(self, Self::CreateRealm) {
            validate_path_identifier(self, "realm", realm)?;
        }
        match self {
            Self::CreateUser => Ok(format!("/admin/realms/{realm}/users")),
            Self::DeleteUser => {
                let uid = user_id.ok_or_else(|| {
                    CamelError::InvalidUri("deleteUser requires userId parameter".into())
                })?;
                validate_path_identifier(self, "userId", uid)?;
                Ok(format!("/admin/realms/{realm}/users/{uid}"))
            }
            Self::GetUser => {
                let uid = user_id.ok_or_else(|| {
                    CamelError::InvalidUri("getUser requires userId parameter".into())
                })?;
                validate_path_identifier(self, "userId", uid)?;
                Ok(format!("/admin/realms/{realm}/users/{uid}"))
            }
            Self::CreateRole => Ok(format!("/admin/realms/{realm}/roles")),
            Self::AssignRole => {
                let uid = user_id.ok_or_else(|| {
                    CamelError::InvalidUri("assignRole requires userId parameter".into())
                })?;
                validate_path_identifier(self, "userId", uid)?;
                Ok(format!(
                    "/admin/realms/{realm}/users/{uid}/role-mappings/realm"
                ))
            }
            Self::CreateClient => Ok(format!("/admin/realms/{realm}/clients")),
            Self::CreateRealm => Ok("/admin/realms".to_string()),
        }
    }
}

fn validate_path_identifier(
    operation: &AdminOperation,
    field: &str,
    value: &str,
) -> Result<(), CamelError> {
    let invalid = value.is_empty()
        || value == "."
        || value == ".."
        || value.chars().any(|c| {
            matches!(c, '/' | '\\' | '?' | '#' | '%') || c.is_whitespace() || c.is_control()
        });
    if invalid {
        return Err(CamelError::ProcessorError(format!(
            "keycloak admin operation {operation}: invalid {field}: must be a single URL path segment"
        )));
    }
    Ok(())
}

impl fmt::Display for AdminOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CreateUser => write!(f, "createUser"),
            Self::DeleteUser => write!(f, "deleteUser"),
            Self::GetUser => write!(f, "getUser"),
            Self::CreateRole => write!(f, "createRole"),
            Self::AssignRole => write!(f, "assignRole"),
            Self::CreateClient => write!(f, "createClient"),
            Self::CreateRealm => write!(f, "createRealm"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_operation_from_str_all_variants() {
        let variants = [
            ("createUser", AdminOperation::CreateUser),
            ("deleteUser", AdminOperation::DeleteUser),
            ("getUser", AdminOperation::GetUser),
            ("createRole", AdminOperation::CreateRole),
            ("assignRole", AdminOperation::AssignRole),
            ("createClient", AdminOperation::CreateClient),
            ("createRealm", AdminOperation::CreateRealm),
        ];
        for (s, expected) in variants {
            let parsed: AdminOperation = s.parse().unwrap();
            assert_eq!(parsed, expected);
            assert_eq!(parsed.to_string(), s);
        }
    }

    #[test]
    fn admin_operation_from_str_unknown_returns_error() {
        let result: Result<AdminOperation, CamelError> = "bogus".parse();
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("unknown keycloak admin operation: 'bogus'"));
    }

    #[test]
    fn admin_operation_http_methods() {
        assert_eq!(AdminOperation::CreateUser.http_method(), "POST");
        assert_eq!(AdminOperation::CreateRole.http_method(), "POST");
        assert_eq!(AdminOperation::CreateClient.http_method(), "POST");
        assert_eq!(AdminOperation::CreateRealm.http_method(), "POST");
        assert_eq!(AdminOperation::AssignRole.http_method(), "POST");
        assert_eq!(AdminOperation::DeleteUser.http_method(), "DELETE");
        assert_eq!(AdminOperation::GetUser.http_method(), "GET");
    }

    #[test]
    fn admin_operation_build_path_create_user() {
        let path = AdminOperation::CreateUser
            .build_path("myrealm", None)
            .unwrap();
        assert_eq!(path, "/admin/realms/myrealm/users");
    }

    #[test]
    fn admin_operation_build_path_delete_user_missing_id_returns_error() {
        let result = AdminOperation::DeleteUser.build_path("myrealm", None);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("deleteUser requires userId parameter"));
    }

    #[test]
    fn admin_operation_build_path_create_realm_no_realm_in_path() {
        let path = AdminOperation::CreateRealm
            .build_path("ignored-realm", None)
            .unwrap();
        assert_eq!(path, "/admin/realms");
    }

    #[test]
    fn build_path_rejects_invalid_user_id_for_each_operation() {
        let cases = [
            (AdminOperation::DeleteUser, "deleteUser"),
            (AdminOperation::GetUser, "getUser"),
            (AdminOperation::AssignRole, "assignRole"),
        ];
        for (op, name) in cases {
            let result = op.build_path("test", Some("a/b"));
            match result {
                Err(CamelError::ProcessorError(msg)) => {
                    assert_eq!(
                        msg,
                        format!(
                            "keycloak admin operation {name}: invalid userId: must be a single URL path segment"
                        )
                    );
                    assert!(!msg.contains("a/b"));
                }
                other => panic!("expected ProcessorError for {name}, got {other:?}"),
            }
        }
    }

    #[test]
    fn build_path_rejects_each_forbidden_user_id_form() {
        let values = [
            "", ".", "..", "a/b", "a\\b", "a?b", "a#b", "a%b", "a\nb", "a\u{0}b", "user-id ",
            "user id",
        ];
        for value in values {
            let result = AdminOperation::GetUser.build_path("test", Some(value));
            match result {
                Err(CamelError::ProcessorError(msg)) => {
                    assert!(msg.contains("getUser"), "message: {msg}");
                    if value.is_empty() {
                        assert_eq!(
                            msg,
                            "keycloak admin operation getUser: invalid userId: must be a single URL path segment"
                        );
                    } else {
                        assert!(
                            !msg.contains(value),
                            "message must not contain {value:?}: {msg}"
                        );
                    }
                }
                other => panic!("expected ProcessorError for {value:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn build_path_accepts_valid_uuid_user_id() {
        let path = AdminOperation::DeleteUser
            .build_path("test", Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"))
            .unwrap();
        assert_eq!(
            path,
            "/admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"
        );
    }

    #[test]
    fn build_path_rejects_invalid_realm() {
        let operations = [
            (AdminOperation::CreateUser, "createUser", None),
            (AdminOperation::DeleteUser, "deleteUser", Some("valid-id")),
        ];
        let realms = ["", "../other", "a/b", "a?b", "realm "];
        for (op, name, user_id) in &operations {
            for realm in realms {
                let result = op.build_path(realm, *user_id);
                match result {
                    Err(CamelError::ProcessorError(msg)) => {
                        assert!(msg.contains(*name), "message: {msg}");
                        if realm.is_empty() {
                            assert_eq!(
                                msg,
                                format!(
                                    "keycloak admin operation {name}: invalid realm: must be a single URL path segment"
                                )
                            );
                        } else {
                            assert!(
                                !msg.contains(realm),
                                "message must not contain {realm:?}: {msg}"
                            );
                        }
                    }
                    other => {
                        panic!("expected ProcessorError for {name} realm {realm:?}, got {other:?}")
                    }
                }
            }
        }
    }

    #[test]
    fn build_path_create_realm_ignores_unused_identifiers() {
        let path = AdminOperation::CreateRealm
            .build_path("../other", Some("a/b"))
            .unwrap();
        assert_eq!(path, "/admin/realms");
    }
}
