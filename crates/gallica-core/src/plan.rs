//! Cost estimates.

use gallica::QuotaClass;
use gallica::iiif::MAX_DIMENSION;

use crate::settings::{Settings, VariantSpec};
use crate::state::{Estimate, PlanItem, Resolved};

/// Average number of views per issue, used until real page lists arrive.
pub const DEFAULT_VIEWS_PER_ISSUE: u32 = 8;

/// Rough size of one image for a variant.
pub fn bytes_guess_per_view(variant: VariantSpec) -> u64 {
    match variant {
        VariantSpec::Thumbnail => 8_000,
        VariantSpec::LowRes => 30_000,
        VariantSpec::MedRes => 90_000,
        VariantSpec::HighRes => 300_000,
        VariantSpec::Width(w) => {
            // Scale a newspaper page, 650 kB at 1500 px wide, by the area
            // ratio.
            let ratio = w.min(MAX_DIMENSION) as f64 / MAX_DIMENSION as f64;
            ((650_000.0 * ratio * ratio) as u64).max(20_000)
        }
        // Half the master: about 2400×3300 px for a newspaper page.
        VariantSpec::Full => 1_500_000,
    }
}

/// Estimates the cost of downloading `items`.
pub fn estimate(resolved: &Resolved, items: &[PlanItem], settings: &Settings) -> Estimate {
    let views_known = items.iter().all(|i| i.views.is_some());
    let views: u64 = items
        .iter()
        .map(|i| i.views.unwrap_or(DEFAULT_VIEWS_PER_ISSUE) as u64)
        .sum();
    let image_class = settings.variant.quota_class();
    let quotas = settings.quotas();
    let text_requests = if settings.save_text {
        items.len() as u64
    } else {
        0
    };
    // Two metadata requests per item (record, page list), plus the per-year
    // issue lists already made while planning a periodical.
    let metadata_requests = 2 * items.len() as u64
        + if resolved.is_periodical() {
            items
                .iter()
                .filter_map(|i| i.year)
                .collect::<std::collections::BTreeSet<_>>()
                .len() as u64
        } else {
            0
        };
    let bytes_guess = views * bytes_guess_per_view(settings.variant);
    // The slowest of the limits decides: the image class, its transfer
    // volume, the text exports, and the ceiling shared by every request.
    let minimum = [
        quotas.minimum_duration(image_class, views),
        quotas.minimum_transfer_duration(image_class, bytes_guess),
        quotas
            .minimum_duration(QuotaClass::DocumentText, text_requests)
            .filter(|_| text_requests > 0),
        quotas.minimum_duration_overall(metadata_requests + views + text_requests),
    ]
    .into_iter()
    .flatten()
    .max();
    Estimate {
        items: items.len(),
        views,
        views_known,
        metadata_requests,
        image_requests: views,
        image_class,
        text_requests,
        minimum,
        bytes_guess,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gallica::Ark;

    fn items(n: usize, views: Option<u32>) -> Vec<PlanItem> {
        (0..n)
            .map(|i| PlanItem {
                id: i,
                ark: Ark::new(format!("bpt6k{i:08}")).unwrap(),
                date: None,
                year: Some(1900 + (i / 10) as u16),
                label: String::new(),
                views,
            })
            .collect()
    }

    #[test]
    fn estimates_use_quotas() {
        let resolved = Resolved::Periodical {
            ark: Ark::new("cb327110547").unwrap(),
            title: None,
            years: vec![],
            total_issues: None,
        };
        let mut settings = Settings {
            variant: VariantSpec::Full,
            ..Settings::default()
        };
        let e = estimate(&resolved, &items(20, None), &settings);
        assert_eq!(e.items, 20);
        assert_eq!(e.views, 160);
        assert!(!e.views_known);
        assert_eq!(e.image_class, QuotaClass::IiifImage);
        // 240 MB at 15 MB per minute, the first 15 MB being free.
        assert_eq!(e.minimum, Some(std::time::Duration::from_secs(60 * 15)));
        assert_eq!(e.metadata_requests, 40 + 2);
        assert_eq!(e.bytes_guess, 160 * 1_500_000);

        // 200 previews: 50 per minute.
        settings.variant = VariantSpec::HighRes;
        let e = estimate(&resolved, &items(20, Some(10)), &settings);
        assert!(e.views_known);
        assert_eq!(e.views, 200);
        assert_eq!(e.image_class, QuotaClass::Preview);
        assert_eq!(e.minimum, Some(std::time::Duration::from_secs(60 * 3)));

        // 20 whole texts at 6 per minute take as long.
        settings.save_text = true;
        let e = estimate(&resolved, &items(20, Some(10)), &settings);
        assert_eq!(e.text_requests, 20);
        assert_eq!(e.minimum, Some(std::time::Duration::from_secs(60 * 3)));

        // Many small items: the ceiling of 150 requests per minute decides,
        // with 420 metadata and 200 image requests here.
        settings.save_text = false;
        settings.variant = VariantSpec::Width(300);
        let e = estimate(&resolved, &items(200, Some(1)), &settings);
        assert_eq!(e.metadata_requests, 420);
        assert_eq!(e.minimum, Some(std::time::Duration::from_secs(60 * 4)));

        settings.quotas = Some(gallica::Quotas::unlimited());
        let e = estimate(&resolved, &items(200, Some(1)), &settings);
        assert_eq!(e.minimum, None);
    }
}
