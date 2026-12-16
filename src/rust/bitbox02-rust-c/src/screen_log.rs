// SPDX-License-Identifier: Apache-2.0

extern crate std;

use serde::ser::{SerializeMap, Serializer};
use std::io::Write;
use tracing::{Event, Metadata, Subscriber, field, span};

struct ScreenLog {
    quiet: bool,
}

impl Subscriber for ScreenLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == bitbox_hal::ui::log::TARGET
    }

    fn event(&self, event: &Event<'_>) {
        crate::simulator_input::on_screen(event);
        if self.quiet {
            return;
        }
        let mut stdout = std::io::stdout().lock();
        let mut serializer = serde_json::Serializer::new(&mut stdout);
        let mut fields = Fields(serializer.serialize_map(None).unwrap());
        fields
            .0
            .serialize_entry("level", event.metadata().level().as_str())
            .unwrap();
        event.record(&mut fields);
        fields.0.end().unwrap();
        writeln!(stdout).unwrap();
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        unreachable!()
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

struct Fields<M>(M);

impl<M: SerializeMap<Error = serde_json::Error>> field::Visit for Fields<M> {
    fn record_str(&mut self, field: &field::Field, value: &str) {
        self.0.serialize_entry(field.name(), &value).unwrap();
    }

    fn record_bool(&mut self, field: &field::Field, value: bool) {
        self.0.serialize_entry(field.name(), &value).unwrap();
    }

    fn record_u64(&mut self, field: &field::Field, value: u64) {
        self.0.serialize_entry(field.name(), &value).unwrap();
    }

    fn record_debug(&mut self, field: &field::Field, value: &dyn core::fmt::Debug) {
        self.0
            .serialize_entry(field.name(), &format_args!("{value:?}"))
            .unwrap();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_simulator_init_screen_log(quiet: bool) {
    tracing::subscriber::set_global_default(ScreenLog { quiet }).unwrap();
}
