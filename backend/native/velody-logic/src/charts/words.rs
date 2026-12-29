//! Units from `backend/stage/charts.py` and display names from `backend/stage/lookup.py`.

pub(super) const UNITS: &[&str] = &[
    "세", "살", "cm", "mm", "km", "m", "kg", "g", "톤", "명", "만 명", "만명", "원", "만 원", "만원", "억 원", "억원", "조 원", "조원",
    "달러", "%", "점", "골", "개", "대", "시간", "분", "초", "km/h", "㎡", "km²", "㎢", "층", "편", "kcal", "℃",
];

pub(super) const COINS: &[(&str, &str)] = &[
    ("HKD", "홍콩 달러"),
    ("TWD", "대만 달러"),
    ("AUD", "호주 달러"),
    ("CAD", "캐나다 달러"),
    ("SGD", "싱가포르 달러"),
    ("USD", "달러"),
    ("KRW", "원"),
    ("JPY", "엔"),
    ("EUR", "유로"),
    ("GBP", "파운드"),
    ("CNY", "위안"),
    ("THB", "바트"),
    ("VND", "동"),
    ("CHF", "프랑"),
    ("IDR", "루피아"),
    ("PHP", "페소"),
];
