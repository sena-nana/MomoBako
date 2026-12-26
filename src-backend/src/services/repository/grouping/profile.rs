//! 一个字段在范围里长什么样：有哪些取值、各有几件，数值怎么分布。编辑一个条件时用。

use super::super::conditions::{field_type, FieldType, Subject};
use super::*;

/// 数值最多分成几段。
const BUCKETS: usize = 20;
/// 最大和最小差这么多倍时按倍数分段，不然几件大的会把其余的挤进第一段。
const LOG_RATIO: f64 = 50.0;

/// 看一个字段。范围里别带着正在编辑的那一条，不然只看得到它已经选中的。
pub(in super::super) fn load_field_profile(
    state: &RepositoryState,
    request: FieldProfileRequest,
) -> Result<FieldProfile, String> {
    let context = ScopeContext::open(state, request.scope)?;
    let field = canonical_field(request.field.trim()).to_string();
    let kind = field_type(&field).ok_or_else(|| format!("unknown field: {field}"))?;
    let mut candidates = context.candidates(&context.condition, &[&field])?;
    let mut items = std::mem::take(&mut candidates.items);
    items.retain(|item| candidates.verdict(&context.condition, item) == Verdict::Yes);

    let mut tallies = BTreeMap::<String, Tally>::new();
    let mut numbers = Vec::new();
    let (mut missing, mut numeric) = (0, 0);
    for item in &items {
        let subject = candidates.subject(item);
        let before = numbers.len();
        if matches!(kind, FieldType::Number | FieldType::Open) {
            let found = subject.values(split_field(&field).0);
            numbers.extend(found.iter().filter_map(json_value_to_f64));
        }
        numeric += usize::from(numbers.len() > before);
        if kind == FieldType::Number {
            missing += usize::from(numbers.len() == before);
            continue;
        }
        let values = values_of(&subject, &field, kind);
        missing += usize::from(values.is_empty());
        for value in values {
            tallies.entry(value.key.clone()).or_default().add(value);
        }
    }
    let distinct = tallies.len();
    let mut values = finish(tallies);
    if let Some(limit) = request.limit.filter(|limit| *limit > 0) {
        values.truncate(limit);
    }
    // 混着文字的字段（「1/12」这样的音轨号）只有大多数是数时才画分布。
    let filled = items.len() - missing;
    let spread = (numeric > 0 && numeric * 10 >= filled * 9)
        .then(|| spread(&mut numbers))
        .flatten();
    Ok(FieldProfile {
        repo_id: context.repo.summary.repo_id.clone(),
        field,
        total: items.len(),
        values,
        distinct,
        missing,
        spread,
    })
}

/// 一件素材这个字段的取值，和条件里 `is`、`near`、`within` 比较的是同一份。
fn values_of(subject: &Subject<'_>, field: &str, kind: FieldType) -> Vec<FieldValue> {
    match kind {
        FieldType::Open => field_values(subject.asset, subject.metadata, field),
        FieldType::Color => subject
            .color_families()
            .into_iter()
            .filter_map(FieldValue::of)
            .collect(),
        // 文件夹连同它上面的每一级都算，和「在这个文件夹里」的意思一样。
        FieldType::Folder => {
            let path = &subject.asset.path;
            path.match_indices('/')
                .filter_map(|(at, _)| FieldValue::of(&path[..at]))
                .collect()
        }
        FieldType::Text => subject
            .values(field)
            .iter()
            .filter_map(|value| FieldValue::of(&json_value_to_search_text(value)))
            .collect(),
        FieldType::Number | FieldType::Time | FieldType::Everything => Vec::new(),
    }
}

/// 把数值分成几段数出来。
///
/// 算法：差得多而且都是正数时，每段的两头是固定的倍数，否则等宽；都是整数、又只差几个时一个数一段。
/// 只有一个值时不成分布。
fn spread(numbers: &mut Vec<f64>) -> Option<NumberSpread> {
    numbers.retain(|number| number.is_finite());
    let min = numbers.iter().copied().reduce(f64::min)?;
    let max = numbers.iter().copied().reduce(f64::max)?;
    if min >= max {
        return None;
    }
    let whole = numbers.iter().all(|number| number.fract() == 0.0);
    let one_by_one = whole && max - min < BUCKETS as f64;
    let (count, end) = if one_by_one {
        ((max - min) as usize + 1, max + 1.0)
    } else {
        (BUCKETS, max)
    };
    let log = count == BUCKETS && min > 0.0 && max / min >= LOG_RATIO;
    let bounds = (0..=count)
        .map(|at| {
            let part = at as f64 / count as f64;
            if at == count {
                end
            } else if log {
                min * (max / min).powf(part)
            } else {
                min + (end - min) * part
            }
        })
        .collect::<Vec<_>>();
    let mut counts = vec![0; count];
    for number in numbers.iter() {
        let at = bounds.partition_point(|bound| bound <= number);
        counts[at.clamp(1, count) - 1] += 1;
    }
    Some(NumberSpread {
        bounds,
        counts,
        one_by_one,
        min,
        max,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 差得远按倍数分，差几个整数时一个数一段，每件都数到。
    #[test]
    fn numbers_split_by_ratio_or_one_by_one() {
        let mut sizes = vec![1_000.0, 2_000.0, 1_000_000.0, 900_000_000.0];
        let found = spread(&mut sizes).expect("spread");
        assert_eq!(found.counts.len(), BUCKETS);
        assert_eq!(found.counts.iter().sum::<usize>(), 4);
        assert_eq!((found.counts[0], found.counts[BUCKETS - 1]), (1, 1));
        let step = found.bounds[1] / found.bounds[0];
        assert!((found.bounds[11] / found.bounds[10] - step).abs() < 1e-6);

        let mut stars = vec![1.0, 5.0, 5.0, 3.0];
        let found = spread(&mut stars).expect("spread");
        assert_eq!(found.counts, [1, 0, 1, 0, 2]);
        assert!(found.one_by_one);
        assert_eq!((found.min, found.max), (1.0, 5.0));

        assert_eq!(spread(&mut vec![7.0, 7.0]), None);
        assert_eq!(spread(&mut Vec::new()), None);
    }
}
