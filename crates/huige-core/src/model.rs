//! Generation routes supplied by the host. A prompt syntax profile or a text
//! provider is not a generation adapter. Discovery and pricing never generate.
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    CloudApi,
    ComfyUi,
    RustNative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    TextToImage,
    ImageToImage,
    Inpaint,
    MultiReference,
    ArtistTags,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelDescriptor {
    pub id: String,
    pub backend: Backend,
    pub capabilities: Vec<Capability>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostUnit {
    /// Exactly one millionth of a US dollar.
    UsdMicros,
    /// Integer units scoped to one host-selected provider and billing account.
    /// Never combine distinct credit pools or infer an exchange rate.
    ProviderCredits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub unit: CostUnit,
    pub amount: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    InvalidId,
    UnknownRoute,
    Unsupported(Capability),
    MissingOperation,
    InvalidQuantity,
    CostOverflow,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => f.write_str("invalid generation model id"),
            Self::UnknownRoute => f.write_str("generation model/backend is not registered"),
            Self::Unsupported(cap) => write!(f, "unsupported generation capability: {cap:?}"),
            Self::MissingOperation => f.write_str("quote requires an image operation"),
            Self::InvalidQuantity => f.write_str("image count must be positive"),
            Self::CostOverflow => f.write_str("cost exceeds integer range"),
        }
    }
}

impl std::error::Error for ModelError {}

#[derive(Clone, Debug)]
pub struct Request {
    pub prompt: String,
    pub seed: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Output {
    pub local_path: std::path::PathBuf,
}

pub trait ModelAdapter: Send + Sync {
    fn descriptor(&self) -> &ModelDescriptor;
    /// Local, side-effect-free upper bound per output. Return None for dynamic
    /// or unverified pricing. Only an explicit zero is free.
    fn unit_cost(&self) -> Option<Cost> {
        None
    }
    fn generate(&self, request: &Request) -> Result<Output, String>;
}

#[derive(Default)]
pub struct Registry {
    adapters: Vec<Box<dyn ModelAdapter>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id == id.trim() && !id.chars().any(char::is_control)
}

impl Registry {
    pub fn register(&mut self, adapter: Box<dyn ModelAdapter>) -> Result<(), &'static str> {
        let d = adapter.descriptor();
        if !valid_id(&d.id) {
            return Err("invalid generation model id");
        }
        if d.capabilities.is_empty()
            || d.capabilities
                .iter()
                .enumerate()
                .any(|(index, cap)| d.capabilities[..index].contains(cap))
        {
            return Err("empty or duplicate generation capabilities");
        }
        if self.find(&d.id, d.backend).is_some() {
            return Err("duplicate model/backend");
        }
        self.adapters.push(adapter);
        Ok(())
    }

    /// Public metadata only. No provider settings, endpoint or credentials.
    pub fn descriptors(&self) -> impl Iterator<Item = &ModelDescriptor> {
        self.adapters.iter().map(|a| a.descriptor())
    }

    pub fn find(&self, id: &str, backend: Backend) -> Option<&dyn ModelAdapter> {
        self.adapters
            .iter()
            .find(|a| a.descriptor().id == id && a.descriptor().backend == backend)
            .map(|a| a.as_ref())
    }

    /// No fallback to another backend. A successful lookup is not authorization.
    pub fn resolve(
        &self,
        id: &str,
        backend: Backend,
        required: &[Capability],
    ) -> Result<&dyn ModelAdapter, ModelError> {
        if !valid_id(id) {
            return Err(ModelError::InvalidId);
        }
        let adapter = self.find(id, backend).ok_or(ModelError::UnknownRoute)?;
        for &cap in required {
            if !adapter.descriptor().capabilities.contains(&cap) {
                return Err(ModelError::Unsupported(cap));
            }
        }
        Ok(adapter)
    }

    /// Amount to reserve, not the final charge. Unknown costs cannot be
    /// interpreted as zero. The caller owns consent, pool binding and budget.
    pub fn quote(
        &self,
        id: &str,
        backend: Backend,
        required: &[Capability],
        count: u32,
    ) -> Result<Option<Cost>, ModelError> {
        if count == 0 {
            return Err(ModelError::InvalidQuantity);
        }
        let adapter = self.resolve(id, backend, required)?;
        if !required.iter().any(|cap| {
            matches!(
                cap,
                Capability::TextToImage | Capability::ImageToImage | Capability::Inpaint
            )
        }) {
            return Err(ModelError::MissingOperation);
        }
        let Some(mut cost) = adapter.unit_cost() else {
            return Ok(None);
        };
        cost.amount = cost
            .amount
            .checked_mul(u64::from(count))
            .ok_or(ModelError::CostOverflow)?;
        Ok(Some(cost))
    }
}
