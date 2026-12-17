use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::BulkerConfig;

/// Deserialize a Vec that treats null as an empty Vec.
fn null_as_empty_vec<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<Vec<T>>::deserialize(deserializer).map(|v| v.unwrap_or_default())
}

/// Parsed registry path components.
#[derive(Debug, Clone)]
pub struct CrateVars {
    pub namespace: String,
    pub crate_name: String,
    pub tag: String,
}

impl CrateVars {
    /// Display as "namespace/crate_name:tag"
    pub fn display_name(&self) -> String {
        format!("{}/{}:{}", self.namespace, self.crate_name, self.tag)
    }
}

/// Manifest file structure (top-level).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest: ManifestInner,
}

/// Inner manifest data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestInner {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "null_as_empty_vec")]
    pub commands: Vec<PackageCommand>,
    #[serde(default, deserialize_with = "null_as_empty_vec")]
    pub host_commands: Vec<String>,
    #[serde(default, deserialize_with = "null_as_empty_vec")]
    pub imports: Vec<String>,
}

/// A single command entry in the manifest.
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct PackageCommand {
    pub command: String,
    pub docker_image: String,
    /// Program to run inside the container, plus optional fixed arguments, on
    /// one line with shell quoting (see `entrypoint_words`). When unset, both
    /// engines fall back to `pkg.command`. Replaces the deprecated
    /// `docker_command`, `apptainer_command`, `singularity_command` chain.
    #[serde(default)]
    pub entrypoint: Option<String>,
    #[serde(default)]
    pub docker_command: Option<String>,
    #[serde(default)]
    pub docker_args: Option<String>,
    #[serde(default)]
    pub dockerargs: Option<String>,
    #[serde(default, alias = "singularity_args")]
    pub apptainer_args: Option<String>,
    #[serde(default, alias = "singularity_command")]
    pub apptainer_command: Option<String>,
    #[serde(default)]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub envvars: Vec<String>,
    #[serde(default)]
    pub no_user: bool,
    #[serde(default)]
    pub no_network: bool,
    #[serde(default)]
    pub no_default_volumes: bool,
    #[serde(default)]
    pub no_default_envvars: bool,
    #[serde(default)]
    pub workdir: Option<String>,
}

impl PackageCommand {
    /// Program plus fixed arguments. None when `entrypoint` is unset.
    ///
    /// Called when the command runs, not when the manifest loads, so one bad
    /// entry does not break the whole crate.
    pub(crate) fn entrypoint_words(&self) -> Result<Option<Vec<String>>> {
        let Some(ref ep) = self.entrypoint else { return Ok(None) };
        let words = shell_words::split(ep)
            .with_context(|| format!("'{}': cannot parse entrypoint `{}`", self.command, ep))?;
        if words.first().map_or(true, |w| w.is_empty()) {
            bail!("'{}': entrypoint is blank; name a program or remove the field", self.command);
        }
        Ok(Some(words))
    }

    /// Merge docker_args from the command's `dockerargs` and `docker_args` fields,
    /// plus any extra args passed in (e.g., host-tool-specific or environment).
    pub(crate) fn merged_docker_args(&self, extra_args: &[&str]) -> String {
        let mut all = String::new();
        if let Some(ref da) = self.dockerargs {
            all.push_str(da);
        }
        if let Some(ref da) = self.docker_args {
            if !all.is_empty() { all.push(' '); }
            all.push_str(da);
        }
        for extra in extra_args {
            if !extra.is_empty() {
                if !all.is_empty() { all.push(' '); }
                all.push_str(extra);
            }
        }
        all
    }
}

/// Validate that a crate path component contains only safe characters.
/// Allowed: alphanumeric, hyphen, underscore, dot.
fn validate_crate_component(s: &str, label: &str) -> Result<()> {
    if s.is_empty() {
        bail!("Empty {} in crate path", label);
    }
    if !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        bail!(
            "Invalid {} '{}': only alphanumeric characters, hyphens, underscores, and dots are allowed",
            label, s
        );
    }
    Ok(())
}

/// Parse a single registry path string like "namespace/crate:tag".
///
/// Defaults: namespace = default_namespace (from config), tag = "default".
pub fn parse_registry_path(path: &str, default_namespace: &str) -> Result<CrateVars> {
    let path = path.trim();

    // Split on ':'  to separate name from tag
    let (name_part, tag) = if let Some(idx) = path.rfind(':') {
        (&path[..idx], path[idx + 1..].to_string())
    } else {
        (path, "default".to_string())
    };

    // Split on '/' to separate namespace from crate name
    let (namespace, crate_name) = if let Some(idx) = name_part.find('/') {
        (name_part[..idx].to_string(), name_part[idx + 1..].to_string())
    } else {
        (default_namespace.to_string(), name_part.to_string())
    };

    validate_crate_component(&namespace, "namespace")?;
    validate_crate_component(&crate_name, "crate name")?;
    validate_crate_component(&tag, "tag")?;

    Ok(CrateVars {
        namespace,
        crate_name,
        tag,
    })
}

/// Parse comma-separated registry paths.
pub fn parse_registry_paths(paths: &str, default_namespace: &str) -> Result<Vec<CrateVars>> {
    paths
        .split(',')
        .map(|p| parse_registry_path(p.trim(), default_namespace))
        .collect()
}

pub(crate) fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

/// Build the URL for fetching a manifest from the registry.
fn build_manifest_url(config: &BulkerConfig, cratevars: &CrateVars, filepath: Option<&str>) -> String {
    if let Some(fp) = filepath {
        return fp.to_string();
    }

    let base_url = config.bulker.registry_url.trim_end_matches('/');
    if cratevars.tag == "default" {
        format!(
            "{}/{}/{}.yaml",
            base_url, cratevars.namespace, cratevars.crate_name
        )
    } else {
        format!(
            "{}/{}/{}_{}.yaml",
            base_url, cratevars.namespace, cratevars.crate_name, cratevars.tag
        )
    }
}

/// Load a manifest from a remote URL or local file path.
pub fn load_remote_manifest(
    config: &BulkerConfig,
    registry_path: &str,
    filepath: Option<&str>,
) -> Result<(Manifest, CrateVars)> {
    let cratevars = parse_registry_path(registry_path, &config.bulker.default_namespace)?;
    let url = build_manifest_url(config, &cratevars, filepath);

    log::debug!("Loading manifest from: {}", url);

    let contents = if is_url(&url) {
        let resp = ureq::get(&url)
            .call()
            .with_context(|| format!("Failed to fetch manifest: {}", url))?;
        resp.into_string()
            .with_context(|| format!("Failed to read response from: {}", url))?
    } else {
        std::fs::read_to_string(&url)
            .with_context(|| format!("Failed to read manifest file: {}", url))?
    };

    let manifest: Manifest = serde_yml::from_str(&contents)
        .with_context(|| format!("Failed to parse manifest YAML from: {}", url))?;

    Ok((manifest, cratevars))
}

/// Detect if a crate argument is a local file path (as opposed to a registry path or URL).
pub(crate) fn is_local_path(s: &str) -> bool {
    !is_url(s)
        && (s.starts_with('.')
            || s.starts_with('/')
            || s.ends_with(".yaml")
            || s.ends_with(".yml"))
}

/// Load a local manifest file, returning the parsed Manifest and derived CrateVars.
///
/// Identity resolution priority:
/// 1. `name_override` (from `--name` CLI flag) — always wins
/// 2. `manifest.name` field — parsed with `parse_registry_path()`
/// 3. No name — error
///
/// Tag: from name_override if it includes `:`, else manifest version, else "default".
pub(crate) fn load_local_manifest(
    path: &str,
    name_override: Option<&str>,
    default_namespace: &str,
) -> Result<(CrateVars, Manifest)> {
    let file_path = std::path::Path::new(path);
    let contents = std::fs::read_to_string(file_path)
        .map_err(|e| anyhow::anyhow!("Failed to read local manifest '{}': {}", path, e))?;
    let manifest: Manifest = serde_yml::from_str(&contents)
        .map_err(|e| anyhow::anyhow!("Failed to parse local manifest '{}': {}", path, e))?;

    let cv = if let Some(name) = name_override {
        // --name flag: parse it, and use its tag if present
        parse_registry_path(name, default_namespace)?
    } else if let Some(ref name) = manifest.manifest.name {
        if name.trim().is_empty() {
            bail!("Manifest has empty 'name' field. Add 'name: namespace/crate' or use --name on the CLI.");
        }
        if !name.contains('/') {
            log::warn!(
                "Manifest name '{}' has no namespace, defaulting to '{}/{}'. Add a namespace to the name field.",
                name, default_namespace, name
            );
        }
        let mut cv = parse_registry_path(name, default_namespace)?;
        // If name_override didn't set the tag, use manifest version or "default"
        if !name.contains(':') {
            cv.tag = manifest.manifest.version
                .as_ref()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string())
                .unwrap_or_else(|| "default".to_string());
        }
        cv
    } else {
        bail!("Manifest has no 'name' field. Add 'name: namespace/crate' or use --name on the CLI.");
    };

    Ok((cv, manifest))
}

/// Load a manifest from a URL, returning the parsed Manifest and derived CrateVars.
///
/// Identity resolution follows the same logic as `load_local_manifest`:
/// 1. `name_override` (from `--name` CLI flag) — always wins
/// 2. `manifest.name` field — parsed with `parse_registry_path()`
/// 3. No name — error
pub(crate) fn load_url_manifest(
    url: &str,
    name_override: Option<&str>,
    default_namespace: &str,
) -> Result<(CrateVars, Manifest)> {
    let resp = ureq::get(url)
        .call()
        .with_context(|| format!("Failed to fetch manifest from URL: {}", url))?;
    let contents = resp.into_string()
        .with_context(|| format!("Failed to read response from: {}", url))?;
    let manifest: Manifest = serde_yml::from_str(&contents)
        .with_context(|| format!("Failed to parse manifest YAML from: {}", url))?;

    let cv = if let Some(name) = name_override {
        parse_registry_path(name, default_namespace)?
    } else if let Some(ref name) = manifest.manifest.name {
        if name.trim().is_empty() {
            bail!("Remote manifest has empty 'name' field. Use --name to override.");
        }
        let mut cv = parse_registry_path(name, default_namespace)?;
        if !name.contains(':') {
            cv.tag = manifest.manifest.version
                .as_ref()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string())
                .unwrap_or_else(|| "default".to_string());
        }
        cv
    } else {
        bail!("Remote manifest has no 'name' field. Use --name to override.");
    };

    Ok((cv, manifest))
}

/// Merge a secondary list into a primary list, appending items not already present.
/// Preserves order of the primary list, appends new items in secondary order.
pub(crate) fn merge_lists(primary: &mut Vec<String>, secondary: &[String]) {
    for item in secondary {
        if !primary.contains(item) {
            primary.push(item.clone());
        }
    }
}

/// Compute the apptainer SIF image filename and full path for a docker image.
/// Returns (image_filename, full_path) where full_path includes the image folder if configured.
pub(crate) fn apptainer_image_paths(docker_image: &str, image_folder: Option<&str>) -> (String, String) {
    let (img_ns, img_name, img_tag) = parse_docker_image_path(docker_image);
    let image_filename = format!("{}-{}-{}.sif", img_ns, img_name, img_tag);
    let full_path = image_folder
        .map(|f| format!("{}/{}", f, image_filename))
        .unwrap_or_else(|| image_filename.clone());
    (image_filename, full_path)
}

/// Parse a docker image path into (namespace, image_name, tag) for apptainer.
pub fn parse_docker_image_path(docker_image: &str) -> (String, String, String) {
    // e.g. "quay.io/biocontainers/samtools:1.9--h91753b0_8"
    let (name_part, tag) = if let Some(idx) = docker_image.rfind(':') {
        (&docker_image[..idx], docker_image[idx + 1..].to_string())
    } else {
        (docker_image, "latest".to_string())
    };

    // Get the last path component as image name, rest as namespace
    if let Some(idx) = name_part.rfind('/') {
        let namespace = name_part[..idx].replace('/', "-").replace('.', "-");
        let image = name_part[idx + 1..].to_string();
        (namespace, image, tag)
    } else {
        ("docker".to_string(), name_part.to_string(), tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_registry_path_full() {
        let cv = parse_registry_path("myns/mycrate:v1.0", "bulker").unwrap();
        assert_eq!(cv.namespace, "myns");
        assert_eq!(cv.crate_name, "mycrate");
        assert_eq!(cv.tag, "v1.0");
    }

    #[test]
    fn test_parse_registry_path_no_namespace() {
        let cv = parse_registry_path("mycrate:v1.0", "bulker").unwrap();
        assert_eq!(cv.namespace, "bulker");
        assert_eq!(cv.crate_name, "mycrate");
        assert_eq!(cv.tag, "v1.0");
    }

    #[test]
    fn test_parse_registry_path_no_tag() {
        let cv = parse_registry_path("myns/mycrate", "bulker").unwrap();
        assert_eq!(cv.namespace, "myns");
        assert_eq!(cv.crate_name, "mycrate");
        assert_eq!(cv.tag, "default");
    }

    #[test]
    fn test_parse_registry_path_bare() {
        let cv = parse_registry_path("mycrate", "bulker").unwrap();
        assert_eq!(cv.namespace, "bulker");
        assert_eq!(cv.crate_name, "mycrate");
        assert_eq!(cv.tag, "default");
    }

    #[test]
    fn test_parse_registry_paths_comma() {
        let paths = parse_registry_paths("a/b:1,c/d:2", "bulker").unwrap();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].namespace, "a");
        assert_eq!(paths[0].crate_name, "b");
        assert_eq!(paths[0].tag, "1");
        assert_eq!(paths[1].namespace, "c");
        assert_eq!(paths[1].crate_name, "d");
        assert_eq!(paths[1].tag, "2");
    }

    #[test]
    fn test_parse_registry_path_rejects_shell_injection() {
        assert!(parse_registry_path("demo$(whoami)", "bulker").is_err());
    }

    #[test]
    fn test_parse_registry_path_rejects_semicolon() {
        assert!(parse_registry_path("demo;rm -rf /", "bulker").is_err());
    }

    #[test]
    fn test_parse_registry_path_rejects_backtick() {
        assert!(parse_registry_path("demo`whoami`", "bulker").is_err());
    }

    #[test]
    fn test_parse_registry_path_rejects_spaces() {
        assert!(parse_registry_path("demo crate", "bulker").is_err());
    }

    #[test]
    fn test_parse_registry_path_rejects_quotes() {
        assert!(parse_registry_path("demo\"crate", "bulker").is_err());
    }

    #[test]
    fn test_parse_registry_path_accepts_valid_names() {
        assert!(parse_registry_path("my-ns/my_crate.v2:1.0.0", "bulker").is_ok());
    }

    #[test]
    fn test_parse_registry_path_rejects_empty_crate_name() {
        assert!(parse_registry_path("ns/:tag", "bulker").is_err());
    }

    #[test]
    fn test_build_manifest_url_default_tag_omits_suffix() {
        let config = crate::config::BulkerConfig::test_with_registry("http://hub.bulker.io/");
        let cv = CrateVars {
            namespace: "bulker".to_string(),
            crate_name: "alpine".to_string(),
            tag: "default".to_string(),
        };
        let url = build_manifest_url(&config, &cv, None);
        assert_eq!(url, "http://hub.bulker.io/bulker/alpine.yaml");
    }

    #[test]
    fn test_build_manifest_url_versioned_tag_includes_suffix() {
        let config = crate::config::BulkerConfig::test_with_registry("http://hub.bulker.io/");
        let cv = CrateVars {
            namespace: "databio".to_string(),
            crate_name: "pepatac".to_string(),
            tag: "1.0.13".to_string(),
        };
        let url = build_manifest_url(&config, &cv, None);
        assert_eq!(url, "http://hub.bulker.io/databio/pepatac_1.0.13.yaml");
    }

    #[test]
    fn test_manifest_null_commands_parses_as_empty() {
        let yaml = r#"manifest:
  name: alpine
  commands: null
  host_commands:
  - ls
"#;
        let manifest: Manifest = serde_yml::from_str(yaml).unwrap();
        assert!(manifest.manifest.commands.is_empty());
        assert_eq!(manifest.manifest.host_commands, vec!["ls"]);
    }

    #[test]
    fn test_manifest_null_host_commands_parses_as_empty() {
        let yaml = r#"manifest:
  name: test
  commands:
  - command: cowsay
    docker_image: nsheff/cowsay
  host_commands: null
"#;
        let manifest: Manifest = serde_yml::from_str(yaml).unwrap();
        assert_eq!(manifest.manifest.commands.len(), 1);
        assert!(manifest.manifest.host_commands.is_empty());
    }

    #[test]
    fn test_manifest_null_imports_parses_as_empty() {
        let yaml = r#"manifest:
  name: test
  commands: []
  imports: null
"#;
        let manifest: Manifest = serde_yml::from_str(yaml).unwrap();
        assert!(manifest.manifest.imports.is_empty());
    }


    #[test]
    fn test_parse_docker_image_path() {
        let (ns, img, tag) = parse_docker_image_path("quay.io/biocontainers/samtools:1.9--h91753b0_8");
        assert_eq!(ns, "quay-io-biocontainers");
        assert_eq!(img, "samtools");
        assert_eq!(tag, "1.9--h91753b0_8");
    }

    #[test]
    fn test_parse_docker_image_simple() {
        let (ns, img, tag) = parse_docker_image_path("python:3.7.4");
        assert_eq!(ns, "docker");
        assert_eq!(img, "python");
        assert_eq!(tag, "3.7.4");
    }

    fn write_temp_manifest(yaml: &str) -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        f
    }

    #[test]
    fn test_load_local_manifest_namespaced_name_with_version() {
        let f = write_temp_manifest("manifest:\n  name: bulker/biobase\n  version: 0.1.0\n  commands: []\n");
        let (cv, _) = load_local_manifest(f.path().to_str().unwrap(), None, "bulker").unwrap();
        assert_eq!(cv.namespace, "bulker");
        assert_eq!(cv.crate_name, "biobase");
        assert_eq!(cv.tag, "0.1.0");
    }

    #[test]
    fn test_load_local_manifest_bare_name_defaults_namespace() {
        let f = write_temp_manifest("manifest:\n  name: biobase\n  commands: []\n");
        let (cv, _) = load_local_manifest(f.path().to_str().unwrap(), None, "bulker").unwrap();
        assert_eq!(cv.namespace, "bulker");
        assert_eq!(cv.crate_name, "biobase");
        assert_eq!(cv.tag, "default");
    }

    #[test]
    fn test_load_local_manifest_name_override() {
        let f = write_temp_manifest("manifest:\n  name: bulker/biobase\n  version: 0.1.0\n  commands: []\n");
        let (cv, _) = load_local_manifest(f.path().to_str().unwrap(), Some("databio/custom:2.0"), "bulker").unwrap();
        assert_eq!(cv.namespace, "databio");
        assert_eq!(cv.crate_name, "custom");
        assert_eq!(cv.tag, "2.0");
    }

    #[test]
    fn test_load_local_manifest_no_name_no_override_errors() {
        let f = write_temp_manifest("manifest:\n  commands: []\n");
        let result = load_local_manifest(f.path().to_str().unwrap(), None, "bulker");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("no 'name' field"));
    }

    // ─── is_url / is_local_path tests ─────────────────────────────────

    #[test]
    fn test_is_url_https() {
        assert!(is_url("https://example.com/manifest.yaml"));
    }

    #[test]
    fn test_is_url_http() {
        assert!(is_url("http://hub.bulker.io/bulker/demo.yaml"));
    }

    #[test]
    fn test_is_url_not_registry_path() {
        assert!(!is_url("bulker/demo:default"));
    }

    #[test]
    fn test_is_local_path_returns_false_for_urls() {
        assert!(!is_local_path("https://example.com/manifest.yaml"));
        assert!(!is_local_path("http://hub.bulker.io/bulker/demo.yaml"));
    }

    #[test]
    fn test_is_local_path_returns_true_for_local_files() {
        assert!(is_local_path("./manifest.yaml"));
        assert!(is_local_path("/path/to/file.yaml"));
        assert!(is_local_path("file.yaml"));
        assert!(is_local_path("./crate.yml"));
    }

    #[test]
    fn test_load_local_manifest_no_version_defaults_tag() {
        let f = write_temp_manifest("manifest:\n  name: bulker/biobase\n  commands: []\n");
        let (cv, _) = load_local_manifest(f.path().to_str().unwrap(), None, "bulker").unwrap();
        assert_eq!(cv.tag, "default");
    }

    #[test]
    fn test_apptainer_image_paths_includes_tag() {
        let (filename, _) = apptainer_image_paths("quay.io/biocontainers/samtools:1.9--h91753b0_8", None);
        assert_eq!(filename, "quay-io-biocontainers-samtools-1.9--h91753b0_8.sif");
    }

    #[test]
    fn test_apptainer_image_paths_no_tag_uses_latest() {
        let (filename, _) = apptainer_image_paths("python", None);
        assert_eq!(filename, "docker-python-latest.sif");
    }

    #[test]
    fn test_apptainer_image_paths_different_tags_differ() {
        let (filename1, _) = apptainer_image_paths("org/tool:1.0", None);
        let (filename2, _) = apptainer_image_paths("org/tool:2.0", None);
        assert_ne!(filename1, filename2);
    }

    #[test]
    fn test_apptainer_image_paths_with_folder() {
        let (_, full_path) = apptainer_image_paths("python:3.12", Some("/images"));
        assert_eq!(full_path, "/images/docker-python-3.12.sif");
    }
}
