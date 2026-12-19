use super::{
    FailureOutcome, ToolOutcome, UNAVAILABLE, effectful, gmail_error, invocation_error,
    protocol_error, service_failure, uncertain,
};
use serde_json::{Value, json};

pub(super) const DEPENDENCY_FAILED: &str = "native.plugins.dependencyFailed";
const MAX_CHAIN: usize = 8;

pub(super) struct HostFailure {
    pub error: String,
    pub dependency: Option<DependencyFailure>,
}

pub(super) struct DependencyFailure {
    pub outcome: FailureOutcome,
    pub chain: Vec<Value>,
}

impl From<String> for HostFailure {
    fn from(error: String) -> Self {
        Self {
            error,
            dependency: None,
        }
    }
}

impl From<&str> for HostFailure {
    fn from(error: &str) -> Self {
        error.to_owned().into()
    }
}

impl HostFailure {
    pub fn view_reply(self) -> Result<Value, String> {
        let Some(failure) = self.dependency else {
            return Err(self.error);
        };
        Ok(json!({
            "outcome": "dependencyFailed", "effect": failure.outcome,
            "error": self.error, "dependencyChain": failure.chain
        }))
    }

    // Only called after admission: both identifiers match the captured service.
    pub fn dependency(request: &Value, result: ToolOutcome) -> Self {
        let mut chain = vec![json!({
            "pluginId": request["pluginId"], "exportName": request["exportName"]
        })];
        let mut outcome = FailureOutcome::Unknown;
        let error = match &result {
            ToolOutcome::Completed(result) if result.is_error => {
                let details = &result.details;
                if let Some(code) = details["pluginCode"].as_str() {
                    chain[0]["code"] = json!(code);
                }
                let receipts = details["observations"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice);
                let nested = receipts
                    .iter()
                    .filter(|r| r["error"] == details["error"] && r["dependencyChain"].is_array())
                    .min_by_key(|r| r["uncertain"] != true);
                if let Some(inner) = nested.and_then(|r| r["dependencyChain"].as_array()) {
                    chain.extend(inner.iter().take(MAX_CHAIN - 1).cloned());
                    if inner.len() >= MAX_CHAIN {
                        chain[MAX_CHAIN - 1] = inner[inner.len() - 1].clone();
                        chain[MAX_CHAIN - 1]["intermediateCallsOmitted"] = json!(true);
                    }
                }
                let code = gmail_error(&details["error"])
                    .or_else(|| protocol_error(&details["error"]))
                    .unwrap_or_else(|| {
                        if details["error"] == UNAVAILABLE
                            && receipts.iter().any(|r| {
                                r["operation"] == "dependenciesInvoke" && r["error"] == UNAVAILABLE
                            })
                        {
                            UNAVAILABLE.to_owned()
                        } else {
                            DEPENDENCY_FAILED.to_owned()
                        }
                    });
                outcome = dependency_outcome(request, &code, receipts);
                code
            }
            _ => invocation_error(result),
        };
        Self {
            error,
            dependency: Some(DependencyFailure { outcome, chain }),
        }
    }
}

fn dependency_outcome(request: &Value, code: &str, receipts: &[Value]) -> FailureOutcome {
    // Compaction can discard a successful write. A subsequent validation error
    // must not make the entire invocation appear safe to repeat.
    if receipts.iter().any(|r| {
        r["uncertain"] == true
            || r["operation"] == "earlierObservationsOmitted"
            || (r["error"].is_null() && effectful(r["operation"].as_str()))
    }) {
        return FailureOutcome::Unknown;
    }
    if code == DEPENDENCY_FAILED {
        if receipts
            .iter()
            .all(|r| !effectful(r["operation"].as_str()) || r["outcome"] == "none")
        {
            return FailureOutcome::None;
        }
        return FailureOutcome::Unknown;
    }
    // A worker can throw a known protocol key without performing the operation.
    if !receipts.iter().any(|r| {
        r["error"] == code
            && matches!(
                r["operation"].as_str(),
                Some("dependenciesInvoke" | "protocol" | "gmailInvoke")
            )
    }) {
        return FailureOutcome::Unknown;
    }
    service_failure(request, code).unwrap_or_else(|| {
        if gmail_error(&json!(code)).is_some() && !uncertain(request, &Err(code.to_owned())) {
            FailureOutcome::Failed
        } else {
            FailureOutcome::Unknown
        }
    })
}

impl DependencyFailure {
    pub fn uncertain(&self) -> bool {
        self.outcome == FailureOutcome::Unknown
    }

    pub fn record(&self, receipt: &mut Value) {
        receipt["dependencyChain"] = json!(self.chain);
        receipt["outcome"] = json!(self.outcome);
        receipt["uncertain"] = json!(self.uncertain());
    }
}

pub(super) fn dependency_error(receipt: &Value) -> Option<String> {
    (receipt["operation"] == "dependenciesInvoke" && receipt["error"] == DEPENDENCY_FAILED)
        .then(|| DEPENDENCY_FAILED.to_owned())
}
