use crate::{Error, Request, Transport, TransportFuture};
use serde_json::Value;
use std::{collections::VecDeque, sync::Mutex};

pub(crate) struct Fixtures {
    responses: Mutex<VecDeque<Value>>,
    pub(crate) requests: Mutex<Vec<Request>>,
}

impl Fixtures {
    pub(crate) fn new(responses: Vec<Value>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::default(),
        }
    }
}

impl Transport for Fixtures {
    fn get(&self, request: Request) -> TransportFuture<'_> {
        self.requests.lock().unwrap().push(request);
        let value = self.responses.lock().unwrap().pop_front();
        Box::pin(async move {
            value
                .map(Some)
                .ok_or(Error::Invalid("Fixture responses exhausted"))
        })
    }
}
