//! Read-only list filters. A missing value uses the route default. A malformed
//! value must not silently change the requested page or broaden a query.
use crate::error::{ApiError, ApiResult};

pub(crate) fn positive(raw: Option<&str>, key: &str) -> ApiResult<Option<i64>> {
    raw.map(|raw| {
        let value = raw.trim();
        value
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0 && value.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| ApiError::bad_request(format!("参数 {key} 必须为正整数")))
    })
    .transpose()
}

pub(crate) fn paging(
    page: Option<&str>,
    size: Option<&str>,
    default_size: i64,
    max_size: i64,
) -> ApiResult<(i64, i64)> {
    let page = positive(page, "page")?.unwrap_or(1);
    let size = positive(size, "page_size")?
        .unwrap_or(default_size)
        .min(max_size);
    Ok((page, size))
}

pub(crate) fn validate_keyword(keyword: &str) -> ApiResult<()> {
    if keyword.chars().count() > 500 {
        return Err(ApiError::bad_request("搜索词不能超过 500 个字符"));
    }
    Ok(())
}
