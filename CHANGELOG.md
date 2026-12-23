# Changelog

All notable changes to the CRX Tool project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `--prodversion` / `-p` flag on both `fetch-url` and `download` to override the Chrome product version (`prodversion`) used in the Google download URL
- This makes it possible to pass a current Chrome version when Google's endpoint rejects the default (stale) version, as a workaround for empty/failed downloads

### Changed
- `construct_crx_download_url` now takes the `prodversion` as an argument instead of using a hardcoded constant

## [0.1.0] - 2024-05-23

### Added
- Initial release of CRX Tool
- Support for converting CRX files to ZIP format
- Support for both CRX version 2 and 3 formats
- Command to generate download URLs for Chrome extensions by ID
- Command to download Chrome extensions directly from the Chrome Web Store
- Option to convert downloaded extensions to ZIP format automatically
- Verbose logging options with different detail levels (-v, -vv)
- Simplified command-line interface for better user experience

### Changed
- Modified the convert command to accept a positional argument for input CRX path
- Made the output path optional with automatic generation based on input path

### Technical
- Built with Rust for cross-platform compatibility
- Uses tokio for asynchronous operations
- Implements proper error handling with anyhow
- Provides detailed logging with different verbosity levels