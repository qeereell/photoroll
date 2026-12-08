# HEIC/HEIF Test Fixtures

This directory contains royalty-free and synthetic test fixtures used for automated unit, integration, and E2E verification of HEIC/HEIF support in Photo Roll.

## Provenance and Privacy Guarantee
**NO personal or private user photos are included in this directory.**
All files are either sourced from official open-source conformance suites under permissive licenses (MIT, Apache-2.0, Conformance) or generated programmatically.

## Fixture Inventory

| File | Size (Bytes) | Origin / License | Features Tested |
|---|---|---|---|
| `flat_red_64.heic` | 2,637 | `heif-oxide` testdata (MIT/Apache-2.0) | Minimal 64x64 losslessly encoded HEIC still image without EXIF |
| `rainbow.heic` | 7,080 | `libheif` testdata (LGPL/CC0) | 451x461 multi-color test image |
| `with_alpha.heic` | 8,284 | `libheif` testdata (LGPL/CC0) | 512x512 image with auxiliary alpha channel |
| `lightning_mini.heif` | 19,245 | `libheif` testdata (LGPL/CC0) | Standard `.heif` container with `mif3heic` brand |
| `nokia_c002.heic` | 111,897 | `nokiatech/heif_conformance` (Nokia) | Conformance test vector C002 still image |
| `iphone_7.heic` | 12,288 | PhotoPrism test assets (CC0/Apache-2.0) | HEIC container containing valid EXIF metadata block |
| `missing_exif.heic` | 2,637 | Synthetic derived from `flat_red_64.heic` | Clean fallback when no EXIF metadata is present |
| `corrupted.heic` | 100 | Synthetic truncated header | Resilience to truncated/damaged files (clean error, no panic) |
| `zero_byte.heic` | 0 | Synthetic 0-byte file | Graceful handling of empty files |
| `fake_extension.heic` | 57 | Synthetic plain text file | Non-HEIC payload with HEIC extension |
