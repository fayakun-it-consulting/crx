use anyhow::{Context, Result, anyhow}; // anyhow 用于方便的错误处理
use byteorder::{LittleEndian, ReadBytesExt}; // 用于读取小端整数
use clap::Parser;
use log::{error, info, warn};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

// 定义命令行参数结构体
#[derive(Parser, Debug)]
#[clap(author = "Gemini AI", version = "0.1.0", about = "一个处理 Chrome CRX 文件的命令行工具 (Rust 版本)", long_about = None)]
struct Cli {
    #[clap(subcommand)]
    command: Commands,

    #[clap(short, long, action = clap::ArgAction::Count, global = true, help = "增加日志详细程度 (-v, -vv)")]
    verbose: u8,
}

#[derive(Parser, Debug)]
enum Commands {
    /// 根据扩展ID获取 CRX 下载链接
    FetchUrl {
        /// Chrome 扩展程序的32位ID (例如: gighmmpiobklfepjocnamgkkbiglidom)
        #[clap(short, long)]
        id: String,
        /// Chrome 产品版本 (prodversion)，用于构造下载链接。
        /// 默认值来自 CRX_PROD_VERSION；若旧版本被服务端拒绝，请传一个较新的 Chrome 版本。
        #[clap(short = 'p', long = "prodversion", default_value = CRX_PROD_VERSION)]
        prodversion: String,
    },
    /// 将本地的 .crx 文件转换为 .zip 文件
    Convert {
        /// 输入的 .crx 文件路径
        #[clap(value_parser)]
        input_crx: PathBuf,
        /// 输出的 .zip 文件路径 (可选，如果不指定，将保存到与输入文件相同的目录)
        #[clap(short, long, value_parser, value_name = "OUTPUT_ZIP")]
        output: Option<PathBuf>,
    },
    /// 下载 CRX 文件, 并可选择转换为 ZIP
    Download {
        /// Chrome 扩展程序的32位ID
        #[clap(short, long)]
        id: String,
        /// Chrome 产品版本 (prodversion)，用于构造下载链接。
        /// 默认值来自 CRX_PROD_VERSION；若旧版本被服务端拒绝，请传一个较新的 Chrome 版本。
        #[clap(short = 'p', long = "prodversion", default_value = CRX_PROD_VERSION)]
        prodversion: String,
        /// (可选) 保存下载的 .crx 文件的路径
        #[clap(short = 'o', long = "out-crx", value_parser)]
        output_crx_path: Option<PathBuf>,
        /// (可选) 保存转换后的 .zip 文件的路径. 如果指定此项, 将会自动进行转换.
        #[clap(short = 'z', long = "out-zip", value_parser)]
        output_zip_path: Option<PathBuf>,
    },
}

// CRX 文件相关的常量
const CRX_MAGIC_NUMBER: &[u8; 4] = b"Cr24";
const CRX_DOWNLOAD_BASE_URL: &str = "https://clients2.google.com/service/update2/crx";
const CRX_PROD_VERSION: &str = "124.0.6367.201";
const CRX_NACL_ARCH: &str = "x86-64";

/// 验证并规范化扩展ID
fn validate_and_normalize_id(id_str: &str) -> Result<String> {
    if id_str.len() != 32 {
        return Err(anyhow!("扩展ID '{}' 必须是32个字符长。", id_str));
    }
    if !id_str.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(anyhow!("扩展ID '{}' 必须仅包含字母数字字符。", id_str));
    }
    Ok(id_str.to_ascii_lowercase())
}

/// 根据扩展ID构造CRX下载URL
fn construct_crx_download_url(extension_id: &str, prodversion: &str) -> String {
    format!(
        "{}?response=redirect&prodversion={}&acceptformat=crx2,crx3&x=id%3D{}%26uc&nacl_arch={}",
        CRX_DOWNLOAD_BASE_URL, prodversion, extension_id, CRX_NACL_ARCH
    )
}

/// 将CRX文件数据转换为ZIP文件数据
fn convert_crx_bytes_to_zip_bytes(crx_data: &[u8]) -> Result<Vec<u8>> {
    info!("开始转换CRX数据到ZIP格式...");
    if crx_data.len() < 12 {
        return Err(anyhow!(
            "CRX数据过短，无法解析头部 ({}字节)",
            crx_data.len()
        ));
    }

    if &crx_data[0..4] != CRX_MAGIC_NUMBER {
        return Err(anyhow!("无效的CRX魔数。文件可能不是CRX格式。"));
    }
    info!("CRX魔数验证通过。");

    let mut cursor = Cursor::new(&crx_data[4..]);

    let crx_version = cursor
        .read_u32::<LittleEndian>()
        .context("读取CRX版本号失败")?;
    info!("检测到CRX文件版本: {}", crx_version);

    let zip_start_offset: usize;

    match crx_version {
        2 => {
            if crx_data.len() < 16 {
                return Err(anyhow!("CRX2 文件头部数据不足 ({}字节)", crx_data.len()));
            }
            let public_key_length = cursor
                .read_u32::<LittleEndian>()
                .context("读取CRX2公钥长度失败")? as usize;
            let signature_length = cursor
                .read_u32::<LittleEndian>()
                .context("读取CRX2签名长度失败")? as usize;
            info!(
                "CRX2: 公钥长度 = {}, 签名长度 = {}",
                public_key_length, signature_length
            );

            let header_size = 4 + 4 + 4 + 4;
            zip_start_offset = header_size + public_key_length + signature_length;
        }
        3 => {
            if crx_data.len() < 12 {
                return Err(anyhow!("CRX3 文件头部数据不足 ({}字节)", crx_data.len()));
            }
            let crx3_header_length = cursor
                .read_u32::<LittleEndian>()
                .context("读取CRX3头部长度失败")? as usize;
            info!("CRX3: 头部数据长度 = {}", crx3_header_length);

            let metadata_header_size = 4 + 4 + 4;
            zip_start_offset = metadata_header_size + crx3_header_length;
        }
        _ => {
            return Err(anyhow!("不支持的CRX文件格式版本: {}", crx_version));
        }
    }

    info!("计算出的ZIP数据起始偏移量: {}", zip_start_offset);

    if zip_start_offset >= crx_data.len() {
        return Err(anyhow!(
            "计算的ZIP数据起始偏移量 ({}) 超出文件总长度 ({})。文件可能已损坏或格式不正确。",
            zip_start_offset,
            crx_data.len()
        ));
    }

    let zip_data = crx_data[zip_start_offset..].to_vec();
    info!("成功提取ZIP数据 ({}字节)。", zip_data.len());
    Ok(zip_data)
}

/// 从文件路径读取CRX文件内容，转换为ZIP，并写入到输出文件路径
async fn convert_crx_file_to_zip_file(input_path: &Path, output_path: &Path) -> Result<()> {
    info!("正在从 '{}' 读取CRX文件...", input_path.display());
    let mut crx_file = File::open(input_path)
        .with_context(|| format!("打开CRX输入文件 '{}' 失败", input_path.display()))?;

    let mut crx_data = Vec::new();
    crx_file
        .read_to_end(&mut crx_data)
        .with_context(|| format!("读取CRX文件 '{}' 内容失败", input_path.display()))?;
    info!("CRX文件读取完毕 ({}字节)。", crx_data.len());

    let zip_data = convert_crx_bytes_to_zip_bytes(&crx_data)?;

    info!("正在将ZIP数据写入到 '{}'...", output_path.display());
    let mut zip_file = File::create(output_path)
        .with_context(|| format!("创建ZIP输出文件 '{}' 失败", output_path.display()))?;
    zip_file
        .write_all(&zip_data)
        .with_context(|| format!("写入ZIP数据到文件 '{}' 失败", output_path.display()))?;

    println!(
        "成功将 '{}' 转换为 '{}'",
        input_path.display(),
        output_path.display()
    );
    Ok(())
}

/// 下载文件到内存中的 Vec<u8>
async fn download_file_to_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    info!("开始下载文件从 '{}' 到内存", url);
    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("发送下载请求到 '{}' 失败", url))?;

    if !response.status().is_success() {
        return Err(anyhow!(
            "下载文件失败: URL '{}' 返回 HTTP状态码 {}",
            url,
            response.status()
        ));
    }

    let content = response
        .bytes()
        .await
        .with_context(|| format!("读取来自 '{}' 的响应内容失败", url))?;

    info!("文件成功下载到内存 ({}字节)", content.len());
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
            println!("CRX 下载链接: {}", url);
        }
        Commands::Convert {
            input_crx,
            output,
        } => {
            if !input_crx.exists() || !input_crx.is_file() {
                return Err(anyhow!(
                    "输入文件 '{}' 不存在或不是一个文件。",
                    input_crx.display()
                ));
            }

            // 如果未指定输出路径，则自动生成一个在相同目录下的 .zip 文件路径
            let final_output_zip = match output {
                Some(path) => {
                    if path.is_dir() {
                        return Err(anyhow!(
                            "输出路径 '{}' 是一个目录，请输入一个有效的文件名。",
                            path.display()
                        ));
                    }
                    path
                },
                None => {
                    // 从输入路径提取文件名并更改扩展名为 .zip
                    let stem = input_crx.file_stem().ok_or_else(|| anyhow!("无法获取输入文件名"))?;
                    let mut output_path = input_crx.clone();
                    output_path.set_file_name(stem);
                    output_path.set_extension("zip");
                    info!("未指定输出路径，将使用自动生成的路径: {}", output_path.display());
                    output_path
                }
            };

            if let Some(parent) = final_output_zip.parent() {
                if !parent.exists() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("创建输出目录 '{}' 失败", parent.display()))?;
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
            // 在 output_crx_path 和 output_zip_path 可能被移动之前，记录它们是否被指定
            let was_crx_path_specified = output_crx_path.is_some();
            let was_zip_path_specified = output_zip_path.is_some();

            if !was_crx_path_specified && !was_zip_path_specified {
                warn!("未指定任何输出路径 (--out-crx 或 --out-zip)。将仅尝试获取下载链接并打印。");
                // 注意：如果仅打印链接，则不需要下载。
            }

            let normalized_id = validate_and_normalize_id(&id)?;
            let download_url = construct_crx_download_url(&normalized_id, &prodversion);
            info!("构造的CRX下载链接: {}", download_url);

            // 如果没有指定任何输出路径，只打印链接然后退出
            if !was_crx_path_specified && !was_zip_path_specified {
                println!("CRX 下载链接 (未执行下载或转换): {}", download_url);
                return Ok(()); // 直接返回
            }

            let client = reqwest::Client::new();
            let mut crx_bytes_opt: Option<Vec<u8>> = None;

            // 1. 下载CRX (仅当至少指定了一个输出路径时才下载)
            //  这个条件在上面已经处理了，如果两个路径都未指定，则已提前返回
            match download_file_to_bytes(&client, &download_url).await {
                Ok(downloaded_data) => {
                    crx_bytes_opt = Some(downloaded_data);
                }
                Err(e) => {
                    error!("下载CRX文件失败: {}", e);
                    // 如果下载失败，后续的保存和转换操作将无法进行
                    // crx_bytes_opt 将保持为 None
                }
            }

            // 2. 保存CRX文件 (如果指定了路径 AND 下载成功)
            if let Some(crx_path_val) = output_crx_path.take() {
                if let Some(bytes_to_save) = &crx_bytes_opt {
                    if let Some(parent) = crx_path_val.parent() {
                        if !parent.exists() {
                            std::fs::create_dir_all(parent).with_context(|| {
                                format!("创建CRX输出目录 '{}' 失败", parent.display())
                            })?;
                        }
                    }
                    let mut crx_file = File::create(&crx_path_val).with_context(|| {
                        format!("创建CRX文件 '{}' 失败", crx_path_val.display())
                    })?;
                    crx_file.write_all(bytes_to_save).with_context(|| {
                        format!("写入数据到CRX文件 '{}' 失败", crx_path_val.display())
                    })?;
                    println!("CRX文件已成功下载并保存到: {}", crx_path_val.display());
                } else if was_crx_path_specified {
                    // crx_path_val 被指定了，但是 crx_bytes_opt 是 None (意味着下载失败)
                    error!(
                        "无法保存CRX文件到 '{}'，因为下载失败或数据为空。",
                        crx_path_val.display()
                    );
                }
            }

            // 3. 转换并保存ZIP文件 (如果指定了路径 AND 下载成功)
            if let Some(zip_path_val) = output_zip_path.take() {
                // 使用 .take() 来消耗 Option
                if let Some(bytes_to_convert) = &crx_bytes_opt {
                    if let Some(parent) = zip_path_val.parent() {
                        if !parent.exists() {
                            std::fs::create_dir_all(parent).with_context(|| {
                                format!("创建ZIP输出目录 '{}' 失败", parent.display())
                            })?;
                        }
                    }
                    match convert_crx_bytes_to_zip_bytes(bytes_to_convert) {
                        Ok(zip_data) => {
                            let mut zip_file = File::create(&zip_path_val).with_context(|| {
                                format!("创建ZIP文件 '{}' 失败", zip_path_val.display())
                            })?;
                            zip_file.write_all(&zip_data).with_context(|| {
                                format!("写入数据到ZIP文件 '{}' 失败", zip_path_val.display())
                            })?;
                            println!("CRX文件已成功转换为ZIP并保存到: {}", zip_path_val.display());
                        }
                        Err(e) => {
                            error!(
                                "转换CRX到ZIP失败 (尝试保存到 '{}'): {}",
                                zip_path_val.display(),
                                e
                            );
                        }
                    }
                } else if was_zip_path_specified {
                    // zip_path_val 被指定了，但是 crx_bytes_opt 是 None (意味着下载失败)
                    error!(
                        "无法转换并保存ZIP文件到 '{}'，因为下载失败或CRX数据为空。",
                        zip_path_val.display()
                    );
                }
            }
        }
    }

    Ok(())
}
