//! Publicación del estado de los túneles hacia la UI, con las stats limitadas.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};
use tracing::{info, warn};
use tuki_core::ports::TunnelEvents;
use tuki_core::tunnel::{TunnelId, TunnelSpec, TunnelStats, TunnelStatus};

use crate::tunnel_dto::{LiveState, TunnelDto, to_dto};

/// Destino de los eventos; `AppHandle` es el emisor real.
pub(crate) trait TunnelEventSink: Send + Sync {
    fn emit(&self, tunnels: &[TunnelDto]);
}

impl TunnelEventSink for AppHandle {
    fn emit(&self, tunnels: &[TunnelDto]) {
        if let Err(error) = Emitter::emit(self, "tunnels", tunnels.to_vec()) {
            warn!(event = "tunnel", operation = "emit", result = ?error);
        }
    }
}

/// Limita las stats a un evento por túnel cada 500 ms.
pub(crate) struct TunnelThrottle;

impl TunnelThrottle {
    const INTERVAL: Duration = Duration::from_millis(500);

    fn should_emit(last: Instant, now: Instant) -> bool {
        now.checked_duration_since(last)
            .is_some_and(|elapsed| elapsed >= Self::INTERVAL)
    }
}

#[derive(Default)]
struct TunnelView {
    specs: HashMap<TunnelId, TunnelSpec>,
    live: HashMap<TunnelId, LiveState>,
}

/// Publica el snapshot completo: cambios de estado al instante, stats limitadas.
pub(crate) struct TunnelEmitter {
    sink: Arc<dyn TunnelEventSink>,
    view: Mutex<TunnelView>,
}

impl TunnelEmitter {
    pub(crate) fn new(sink: Arc<dyn TunnelEventSink>) -> Self {
        Self {
            sink,
            view: Mutex::new(TunnelView::default()),
        }
    }

    fn view(&self) -> MutexGuard<'_, TunnelView> {
        self.view
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn snapshot(&self) -> Vec<TunnelDto> {
        let view = self.view();
        view.specs
            .values()
            .map(|spec| to_dto(spec, view.live.get(&spec.id).copied().unwrap_or_default()))
            .collect()
    }

    pub(crate) fn emit(&self) {
        let snapshot = self.snapshot();
        self.sink.emit(&snapshot);
    }

    pub(crate) fn set_specs(&self, specs: Vec<TunnelSpec>) {
        let active: Vec<TunnelId> = specs.iter().map(|spec| spec.id).collect();
        let mut view = self.view();
        view.specs = specs.into_iter().map(|spec| (spec.id, spec)).collect();
        view.live.retain(|id, _| active.contains(id));
    }

    pub(crate) fn upsert_spec(&self, spec: TunnelSpec) {
        self.view().specs.insert(spec.id, spec);
    }

    pub(crate) fn remove_spec(&self, id: TunnelId) {
        let mut view = self.view();
        view.specs.remove(&id);
        view.live.remove(&id);
    }

    pub(crate) fn live(&self, id: TunnelId) -> LiveState {
        self.view().live.get(&id).copied().unwrap_or_default()
    }

    pub(crate) fn status_of(&self, id: TunnelId) -> TunnelStatus {
        self.live(id).status
    }

    /// Actualiza stats y decide si corresponde publicar; `now` facilita el test del throttle.
    pub(crate) fn record_stats(&self, id: TunnelId, stats: TunnelStats, now: Instant) -> bool {
        let should_emit = {
            let mut view = self.view();
            let live = view.live.entry(id).or_default();
            live.stats = stats;
            match live.last_stats {
                Some(last) if !TunnelThrottle::should_emit(last, now) => false,
                _ => {
                    live.last_stats = Some(now);
                    true
                }
            }
        };
        if should_emit {
            self.emit();
        }
        should_emit
    }
}

impl TunnelEvents for TunnelEmitter {
    fn status(&self, id: TunnelId, status: TunnelStatus) {
        self.view().live.entry(id).or_default().status = status;
        info!(
            event = "tunnel",
            operation = "status",
            tunnel = id.get(),
            ?status
        );
        self.emit();
    }

    fn stats(&self, id: TunnelId, stats: TunnelStats) {
        self.record_stats(id, stats, Instant::now());
    }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tuki_core::host::Port;
    use tuki_core::ports::TunnelEvents;
    use tuki_core::session::SessionId;
    use tuki_core::tunnel::{BindAddress, TunnelId, TunnelKind, TunnelSpec, TunnelStats, TunnelStatus};

    use super::{TunnelEmitter, TunnelEventSink, TunnelThrottle};

    fn spec() -> TunnelSpec {
        TunnelSpec::new(
            TunnelId::new(1),
            SessionId::new(3),
            "web",
            TunnelKind::Dynamic {
                bind: BindAddress::loopback(),
                bind_port: Port::default(),
            },
            false,
            false,
        )
        .unwrap()
    }

    #[derive(Clone, Default)]
    struct RecordingEvents {
        batches: Arc<Mutex<Vec<Vec<crate::tunnel_dto::TunnelDto>>>>,
    }

    impl TunnelEventSink for RecordingEvents {
        fn emit(&self, tunnels: &[crate::tunnel_dto::TunnelDto]) {
            self.batches.lock().unwrap().push(tunnels.to_vec());
        }
    }

    #[test]
    fn should_emit_status_changes_and_throttle_stats_when_publishing() {
        let base = std::time::Instant::now() + Duration::from_secs(10);
        assert!(!TunnelThrottle::should_emit(base - Duration::from_millis(499), base));
        assert!(TunnelThrottle::should_emit(base - Duration::from_millis(500), base));

        let sink = RecordingEvents::default();
        let batches = Arc::clone(&sink.batches);
        let emitter = TunnelEmitter::new(Arc::new(sink));
        let tunnel = spec();
        emitter.upsert_spec(tunnel.clone());
        let stats = TunnelStats { bytes_in: 1, bytes_out: 2, connections: 3 };

        emitter.record_stats(tunnel.id, stats, base);
        emitter.record_stats(tunnel.id, stats, base + Duration::from_millis(100));
        assert_eq!(batches.lock().unwrap().len(), 1);
        emitter.record_stats(tunnel.id, stats, base + Duration::from_millis(500));
        assert_eq!(batches.lock().unwrap().len(), 2);

        emitter.status(tunnel.id, TunnelStatus::Active);
        let batches = batches.lock().unwrap();
        assert_eq!(batches.len(), 3);
        assert_eq!(batches.last().unwrap()[0].status, "active");
        assert_eq!(batches.last().unwrap()[0].bytes_in, 1);
    }

}
