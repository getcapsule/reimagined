use crate::{Candidate, Error, ProviderId, Track};
use std::{future::Future, pin::Pin};

pub type ProviderFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<Candidate>, Error>> + Send + 'a>>;

pub trait Provider: Send + Sync {
    fn id(&self) -> &ProviderId;
    fn name(&self) -> &str;
    fn fingerprint(&self) -> String;
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a>;
}
