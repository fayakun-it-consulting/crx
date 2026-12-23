use anyhow::{Context, Result, anyhow}; // for convenient error handling
use byteorder::{LittleEndian, ReadBytesExt}; // for reading little-endian integers
use clap::Parser;
use log::{error, info, warn};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

// Command-line argument structures
#[derive(Parser, Debug)]
#[clap(author = "Gemini AI", version = "0.1.0", about = "A command-line tool for handling Chrome CRX files (Rust version)", long_about = None)]
struct Cli {
    #[clap(subcommand)]
    command: Commands,

    #[clap(short, long, action = clap::ArgAction::Count, global = true, help = "Increase log verbosity (-v, -vv)")]
    verbose: u8,
}

#[derive(Parser, Debug)]
enum Commands {
    /// Get the CRX download link for an extension by ID
    FetchUrl {
        /// 32-character ID of a Chrome extension (e.g.: gighmmpiobklfepjocnamgkkbiglidom)
        #[clap(short, long)]
        id: String,
        /// Chrome product version (prodversion) used to build the download link.
        /// Defaults to CRX_PROD_VERSION; if the server rejects an old version, pass a more recent Chrome version.
        #[clap(short = 'p', long = "prodversion", default_value = CRX_PROD_VERSION)]
        prodversion: String,
    },
    /// Convert a local .crx file into a .zip file
    Convert {
        /// Path to the input .crx file
        #[clap(value_parser)]
        input_crx: PathBuf,
        /// Path to the output .zip file (optional; if not specified, saved in the same directory as the input)
        #[clap(short, long, value_parser, value_name = "OUTPUT_ZIP")]
        output: Option<PathBuf>,
    },
    /// Download the CRX file, with optional conversion to ZIP
    Download {
        /// 32-character ID of a Chrome extension
        #[clap(short, long)]
        id: String,
        /// Chrome product version (prodversion) used to build the download link.
        /// Defaults to CRX_PROD_VERSION; if the server rejects an old version, pass a more recent Chrome version.
        #[clap(short = 'p', long = "prodversion", default_value = CRX_PROD_VERSION)]
        prodversion: String,
        /// (Optional) Path to save the downloaded .crx file
        #[clap(short = 'o', long = "out-crx", value_parser)]
        output_crx_path: Option<PathBuf>,
        /// (Optional) Path to save the converted .zip file. If specified, conversion will be performed automatically.
        #[clap(short = 'z', long = "out-zip", value_parser)]
        output_zip_path: Option<PathBuf>,
    },
}

// Constants related to CRX files
const CRX_MAGIC_NUMBER: &[u8; 4] = b"Cr24";
const CRX_DOWNLOAD_BASE_URL: &str = "https://clients2.google.com/service/update2/crx";
const CRX_PROD_VERSION: &str = "124.0.6367.201";
const CRX_NACL_ARCH: &str = "x86-64";

/// Validate and normalize an extension ID
fn validate_and_normalize_id(id_str: &str) -> Result<String> {
    if id_str.len() != 32 {
        return Err(anyhow!("Extension ID '{}' must be 32 characters long.", id_str));
    }
    if !id_str.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(anyhow!("Extension ID '{}' must contain only alphanumeric characters.", id_str));
    }
    Ok(id_str.to_ascii_lowercase())
}

/// Construct the CRX download URL from an extension ID
fn construct_crx_download_url(extension_id: &str, prodversion: &str) -> String {
    format!(
        "{}?response=redirect&prodversion={}&acceptformat=crx2,crx3&x=id%3D{}%26uc&nacl_arch={}",
        CRX_DOWNLOAD_BASE_URL, prodversion, extension_id, CRX_NACL_ARCH
    )
}

/// Convert CRX file data into ZIP file data
fn convert_crx_bytes_to_zip_bytes(crx_data: &[u8]) -> Result<Vec<u8>> {
    info!("Starting to convert CRX data to ZIP format...");
    if crx_data.len() < 12 {
        return Err(anyhow!(
            "CRX data is too short to parse the header ({} bytes)",
            crx_data.len()
        ));
    }

    if &crx_data[0..4] != CRX_MAGIC_NUMBER {
        return Err(anyhow!("Invalid CRX magic number. The file may not be in CRX format."));
    }
    info!("CRX magic number validated.");

    let mut cursor = Cursor::new(&crx_data[4..]);

    let crx_version = cursor
        .read_u32::<LittleEndian>()
        .context("Failed to read CRX version number")?;
    info!("Detected CRX file version: {}", crx_version);

    let zip_start_offset: usize;

    match crx_version {
        2 => {
            if crx_data.len() < 16 {
                return Err(anyhow!("CRX2 file header data is insufficient ({} bytes)", crx_data.len()));
            }
            let public_key_length = cursor
                .read_u32::<LittleEndian>()
                .context("Failed to read CRX2 public key length")? as usize;
            let signature_length = cursor
                .read_u32::<LittleEndian>()
                .context("Failed to read CRX2 signature length")? as usize;
            info!(
                "CRX2: public key length = {}, signature length = {}",
                public_key_length, signature_length
            );

            let header_size = 4 + 4 + 4 + 4;
            zip_start_offset = header_size + public_key_length + signature_length;
        }
        3 => {
            if crx_data.len() < 12 {
                return Err(anyhow!("CRX3 file header data is insufficient ({} bytes)", crx_data.len()));
            }
            let crx3_header_length = cursor
                .read_u32::<LittleEndian>()
                .context("Failed to read CRX3 header length")? as usize;
            info!("CRX3: header length = {}", crx3_header_length);

            let metadata_header_size = 4 + 4 + 4;
            zip_start_offset = metadata_header_size + crx3_header_length;
        }
        _ => {
            return Err(anyhow!("Unsupported CRX file format version: {}", crx_version));
        }
    }

    info!("Calculated ZIP data start offset: {}", zip_start_offset);

    if zip_start_offset >= crx_data.len() {
        return Err(anyhow!(
            "The calculated ZIP data start offset ({}) exceeds the file's total length ({}). The file may be corrupted or in an invalid format.",
            zip_start_offset,
            crx_data.len()
        ));
    }

    let zip_data = crx_data[zip_start_offset..].to_vec();
    info!("Successfully extracted ZIP data ({} bytes).", zip_data.len());
    Ok(zip_data)
}

/// Read CRX file content from a path, convert it to ZIP, and write to the output path
async fn convert_crx_file_to_zip_file(input_path: &Path, output_path: &Path) -> Result<()> {
    info!("Reading CRX file from '{}'...", input_path.display());
    let mut crx_file = File::open(input_path)
        .with_context(|| format!("Failed to open CRX input file '{}'", input_path.display()))?;

    let mut crx_data = Vec::new();
    crx_file
        .read_to_end(&mut crx_data)
        .with_context(|| format!("Failed to read CRX file '{}' content", input_path.display()))?;
    info!("CRX file read complete ({} bytes).", crx_data.len());

    let zip_data = convert_crx_bytes_to_zip_bytes(&crx_data)?;

    info!("Writing ZIP data to '{}'...", output_path.display());
    let mut zip_file = File::create(output_path)
        .with_context(|| format!("Failed to create ZIP output file '{}'", output_path.display()))?;
    zip_file
        .write_all(&zip_data)
        .with_context(|| format!("Failed to write ZIP data to file '{}'", output_path.display()))?;

    println!(
        "Successfully converted '{}' to '{}'",
        input_path.display(),
        output_path.display()
    );
    Ok(())
}

/// Download a file into memory as a Vec<u8>
async fn download_file_to_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    info!("Starting download of file from '{}' to memory", url);
    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("Failed to send download request to '{}'", url))?;

    if !response.status().is_success() {
        return Err(anyhow!(
            "Failed to download file: URL '{}' returned HTTP status {}",
            url,
            response.status()
        ));
    }

    let content = response
        .bytes()
        .await
        .with_context(|| format!("Failed to read response content from '{}'", url))?;

    info!("File successfully downloaded to memory ({} bytes)", content.len());
    Ok(content.to_vec())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let log_level = match cli.verbose {
        0 => log::LevelFilter::Warn,
        1 => log::LevelFilter::Info,
        2 => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    };
    env_logger::Builder::new().filter_level(log_level).init();

    match cli.command {
        Commands::FetchUrl { id, prodversion } => {
            let normalized_id = validate_and_normalize_id(&id)?;
            let url = construct_crx_download_url(&normalized_id, &prodversion);
            println!("CRX download link: {}", url);
        }
        Commands::Convert {
            input_crx,
            output,
        } => {
            if !input_crx.exists() || !input_crx.is_file() {
                return Err(anyhow!(
                    "Input file '{}' does not exist or is not a file.",
                    input_crx.display()
                ));
            }

            // If no output path is specified, automatically generate a .zip path in the same directory
            let final_output_zip = match output {
                Some(path) => {
                    if path.is_dir() {
                        return Err(anyhow!(
                            "Output path '{}' is a directory, please provide a valid filename.",
                            path.display()
                        ));
                    }
                    path
                },
                None => {
                    // Extract the filename from the input path and change the extension to .zip
                    let stem = input_crx.file_stem().ok_or_else(|| anyhow!("Failed to get input filename"))?;
                    let mut output_path = input_crx.clone();
                    output_path.set_file_name(stem);
                    output_path.set_extension("zip");
                    info!("No output path specified, using auto-generated path: {}", output_path.display());
                    output_path
                }
            };

            if let Some(parent) = final_output_zip.parent() {
                if !parent.exists() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("Failed to create output directory '{}'", parent.display()))?;
                }
            }
            convert_crx_file_to_zip_file(&input_crx, &final_output_zip).await?;
        }
        Commands::Download {
            id,
            prodversion,
            mut output_crx_path,
            mut output_zip_path,
        } => {
            // Record whether these were specified before output_crx_path and output_zip_path are moved
            let was_crx_path_specified = output_crx_path.is_some();
            let was_zip_path_specified = output_zip_path.is_some();

            if !was_crx_path_specified && !was_zip_path_specified {
                warn!("No output path specified (--out-crx or --out-zip). Will only attempt to fetch and print the download link.");
                // Note: no download is needed if we only print the link.
            }

            let normalized_id = validate_and_normalize_id(&id)?;
            let download_url = construct_crx_download_url(&normalized_id, &prodversion);
            info!("Constructed CRX download link: {}", download_url);

            // If no output path was specified, just print the link and exit
            if !was_crx_path_specified && !was_zip_path_specified {
                println!("CRX download link (no download or conversion executed): {}", download_url);
                return Ok(()); // Return directly
            }

            let client = reqwest::Client::new();
            let mut crx_bytes_opt: Option<Vec<u8>> = None;

            // 1. Download the CRX (only download if at least one output path was specified)
            //   This is already handled above; if both paths are unspecified, we return early
            match download_file_to_bytes(&client, &download_url).await {
                Ok(downloaded_data) => {
                    crx_bytes_opt = Some(downloaded_data);
                }
                Err(e) => {
                    error!("Failed to download CRX file: {}", e);
                    // If the download failed, subsequent save and conversion steps cannot proceed
                    // crx_bytes_opt stays None
                }
            }

            // 2. Save the CRX file (if a path was specified AND the download succeeded)
            if let Some(crx_path_val) = output_crx_path.take() {
                if let Some(bytes_to_save) = &crx_bytes_opt {
                    if let Some(parent) = crx_path_val.parent() {
                        if !parent.exists() {
                            std::fs::create_dir_all(parent).with_context(|| {
                                format!("Failed to create CRX output directory '{}'", parent.display())
                            })?;
                        }
                    }
                    let mut crx_file = File::create(&crx_path_val).with_context(|| {
                        format!("Failed to create CRX file '{}'", crx_path_val.display())
                    })?;
                    crx_file.write_all(bytes_to_save).with_context(|| {
                        format!("Failed to write data to CRX file '{}'", crx_path_val.display())
                    })?;
                    println!("CRX file successfully downloaded and saved to: {}", crx_path_val.display());
                } else if was_crx_path_specified {
                    // crx_path_val was specified, but crx_bytes_opt is None (meaning the download failed)
                    error!(
                        "Cannot save CRX file to '{}', because the download failed or the data is empty.",
                        crx_path_val.display()
                    );
                }
            }

            // 3. Convert and save the ZIP file (if a path was specified AND the download succeeded)
            if let Some(zip_path_val) = output_zip_path.take() {
                // Use .take() to move out the Option value
                if let Some(bytes_to_convert) = &crx_bytes_opt {
                    if let Some(parent) = zip_path_val.parent() {
                        if !parent.exists() {
                            std::fs::create_dir_all(parent).with_context(|| {
                                format!("Failed to create ZIP output directory '{}'", parent.display())
                            })?;
                        }
                    }
                    match convert_crx_bytes_to_zip_bytes(bytes_to_convert) {
                        Ok(zip_data) => {
                            let mut zip_file = File::create(&zip_path_val).with_context(|| {
                                format!("Failed to create ZIP file '{}'", zip_path_val.display())
                            })?;
                            zip_file.write_all(&zip_data).with_context(|| {
                                format!("Failed to write data to ZIP file '{}'", zip_path_val.display())
                            })?;
                            println!("CRX file successfully converted to ZIP and saved to: {}", zip_path_val.display());
                        }
                        Err(e) => {
                            error!(
                                "Failed to convert CRX to ZIP (attempting to save to '{}'): {}",
                                zip_path_val.display(),
                                e
                            );
                        }
                    }
                } else if was_zip_path_specified {
                    // zip_path_val was specified, but crx_bytes_opt is None (meaning the download failed)
                    error!(
                        "Cannot convert and save ZIP file to '{}', because the download failed or the CRX data is empty.",
                        zip_path_val.display()
                    );
                }
            }
        }
    }

    Ok(())
}
