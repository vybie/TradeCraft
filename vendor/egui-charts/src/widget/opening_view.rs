use crate::{
    model::{Bar, Timeframe},
    scales::PriceTransform,
};
use egui::Rect;

use super::Chart;

/// An explicitly saved chart view. Prices are stored in instrument units.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct ChartViewport {
    bar_spacing: f32,
    right_offset: f32,
    price_range: [f64; 2],
}

#[derive(Default)]
pub(super) struct OpeningView {
    instrument: Option<(String, Option<Timeframe>)>,
    pending: bool,
    saved: Option<ChartViewport>,
    pending_prices: Option<[f64; 2]>,
    centered_spacing: Option<f32>,
}

impl Chart {
    /// Selects the initial view when the chart first shows a symbol or interval.
    /// The loader runs once per selection, and the view waits for bars and a visible plot.
    pub fn prepare_opening_view(
        &mut self,
        load: impl FnOnce(&str, Option<Timeframe>) -> Option<ChartViewport>,
    ) {
        if self.symbol.is_empty()
            || self
                .opening_view
                .instrument
                .as_ref()
                .is_some_and(|(symbol, interval)| {
                    symbol == &self.symbol && *interval == self.timeframe
                })
        {
            return;
        }
        let saved = load(&self.symbol, self.timeframe).filter(ChartViewport::is_valid);
        self.opening_view = OpeningView {
            instrument: Some((self.symbol.clone(), self.timeframe)),
            pending: true,
            saved,
            ..OpeningView::default()
        };
    }

    /// Lets an explicitly opened layout retain the chart view it already restored.
    pub fn keep_restored_viewport(&mut self) {
        self.opening_view = OpeningView {
            instrument: Some((self.symbol.clone(), self.timeframe)),
            ..OpeningView::default()
        };
    }

    /// Captures the view of the current instrument after it has drawn at least one frame.
    pub fn capture_viewport(&self) -> Option<ChartViewport> {
        if self.opening_view.pending
            || self.replay_time().is_some()
            || self.state.data().is_empty()
            || !self.last_rendered_price_rect.is_positive()
        {
            return None;
        }
        let (bar_spacing, right_offset) = self.get_time_scale_state();
        let range = self.last_price_map.range();
        let transform = self.last_price_map.transform();
        let view = ChartViewport {
            bar_spacing,
            right_offset,
            price_range: [transform.to_price(range.min), transform.to_price(range.max)],
        };
        view.is_valid().then_some(view)
    }

    pub(super) fn apply_opening_time_scale(&mut self, rect: Rect) {
        if self.replay_time().is_some() || rect.width() < 2.0 || rect.height() < 2.0 {
            return;
        }
        let scale = self.state.time_scale();
        let following_center = self.opening_view.centered_spacing == Some(scale.bar_spacing())
            && (scale.right_offset() - scale.live_edge_offset()).abs() < 0.0001;
        if !self.opening_view.pending && !following_center {
            return;
        }
        let Some(latest) = self
            .state
            .shown()
            .iter()
            .rposition(|bar| !bar.is_whitespace())
        else {
            return;
        };
        if following_center {
            self.state.time_scale_mut().center_on_live_bar(latest);
            return;
        }
        self.opening_view.pending = false;
        self.state.price_scale_mut().reset();
        if let Some(saved) = self.opening_view.saved.take() {
            self.apply_synced_time_scale(saved.bar_spacing, saved.right_offset);
            self.opening_view.pending_prices = Some(saved.price_range);
        } else {
            let scale = self.state.time_scale_mut();
            scale.set_bar_spacing((rect.width() / 84.0).clamp(7.0, 18.0));
            scale.center_on_live_bar(latest);
            self.opening_view.centered_spacing = Some(scale.bar_spacing());
        }
    }

    pub(super) fn apply_opening_price_scale(&mut self, transform: PriceTransform) {
        if let Some([low, high]) = self.opening_view.pending_prices.take() {
            self.state
                .price_scale_mut()
                .set_range(transform.to_scale(low), transform.to_scale(high));
            return;
        }
        let Some(spacing) = self.opening_view.centered_spacing else {
            return;
        };
        let scale = self.state.time_scale();
        if scale.bar_spacing() != spacing
            || (scale.right_offset() - scale.live_edge_offset()).abs() >= 0.0001
            || self.state.price_scale().is_manual()
            || self.replay_time().is_some()
        {
            self.opening_view.centered_spacing = None;
            return;
        }
        if let Some([low, high]) = centered_price_range(self.state.shown(), transform) {
            self.state.price_scale_mut().set_automatic_range(low, high);
        }
    }
}

impl ChartViewport {
    fn is_valid(&self) -> bool {
        self.bar_spacing.is_finite()
            && self.bar_spacing > 0.0
            && self.right_offset.is_finite()
            && self.price_range[0].is_finite()
            && self.price_range[1].is_finite()
            && self.price_range[0] < self.price_range[1]
    }
}

fn centered_price_range(bars: &[Bar], transform: PriceTransform) -> Option<[f64; 2]> {
    let mut recent = bars
        .iter()
        .rev()
        .filter(|bar| !bar.is_whitespace())
        .filter_map(|bar| {
            let low = transform.to_scale(bar.low);
            let high = transform.to_scale(bar.high);
            (low.is_finite() && high.is_finite() && low <= high).then_some((low, high))
        })
        .take(32);
    let (low, high) = recent.next()?;
    let center = low.midpoint(high);
    let movement = high - low;
    let mut sizes: Vec<_> = recent
        .map(|(low, high)| high - low)
        .filter(|size| *size > 0.0)
        .collect();
    sizes.sort_unstable_by(f64::total_cmp);
    let typical = sizes.get(sizes.len() / 2).copied().unwrap_or(movement);
    let flat_margin = if center == 0.0 {
        0.01
    } else {
        center.abs() * 0.00001
    };
    // The typical candle takes about one twelfth of the plot. A large live candle
    // gets extra room without letting a single old wick flatten the entire chart.
    let half_span = (typical * 6.0).max(movement * 1.25).max(flat_margin);
    Some([center - half_span, center + half_span])
}
