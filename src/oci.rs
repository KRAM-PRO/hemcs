//! Deterministic chart archives. No shell, external tar, or Docker credential helper.
use crate::{
    aws::Cloud,
    chart::{self, Chart, Target},
    stack::Destination,
};
use anyhow::{Context, Result, bail, ensure};
use aws_sdk_ecr::{primitives::Blob, types::ImageIdentifier};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const LIMIT: usize = 8 * 1024 * 1024;
const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG: &str = "application/vnd.kramecs.chart.config.v1+json";
const LAYER: &str = "application/vnd.kramecs.chart.content.v1.tar+gzip";
fn digest(b: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(b))
}
fn version_tag(version: &str) -> Result<String> {
    semver::Version::parse(version).context("El chart requiere una versión SemVer")?;
    ensure!(version.len() <= 128, "Versión demasiado larga");
    Ok(version.replace('+', "_"))
}
fn allowed(path: &Path) -> bool {
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return false;
    }
    let Some(s) = path.to_str() else { return false };
    if s.contains('\\') || s.contains(':') || s.contains(char::is_control) {
        return false;
    }
    let mut parts = s.split('/').collect::<Vec<_>>();
    while parts.first() == Some(&"charts") && parts.len() > 2 {
        if chart::name(parts[1]).is_err() {
            return false;
        }
        parts.drain(..2);
    }
    match parts.as_slice() {
        ["Chart.yaml" | "values.yaml"] => true,
        [name] => {
            name.starts_with("values-") && name.ends_with(".yaml") && !name.ends_with(".local.yaml")
        }
        ["templates", n] => !n.starts_with('.') && (n.ends_with(".yaml") || n.ends_with(".yml")),
        _ => false,
    }
}
fn files(base: &Path, rel: &Path, out: &mut Vec<PathBuf>, depth: usize) -> Result<()> {
    ensure!(depth <= 8, "Árbol de dependencias demasiado profundo");
    let dir = base.join(rel);
    let meta = Chart::load(&dir)?;
    for folder in [rel.to_owned(), rel.join("templates")] {
        ensure!(
            !base.join(&folder).is_symlink(),
            "No se admiten enlaces simbólicos"
        );
        for entry in fs::read_dir(base.join(&folder))? {
            let entry = entry?;
            let name = folder.join(entry.file_name());
            if allowed(&name) {
                ensure!(
                    entry.file_type()?.is_file(),
                    "El paquete solo admite archivos regulares"
                );
                out.push(name);
                ensure!(out.len() <= 512, "Demasiados archivos en el paquete");
            }
        }
    }
    for dep in &meta.dependencies {
        dep.installed(&dir)?;
        files(base, &rel.join("charts").join(&dep.name), out, depth + 1)?;
    }
    Ok(())
}

pub struct Bundle {
    chart: Chart,
    manifest: Vec<u8>,
    config: Vec<u8>,
    archive: Vec<u8>,
}
fn descriptor(mime: &str, data: &[u8]) -> Value {
    json!({"mediaType":mime,"size":data.len(),"digest":digest(data)})
}
impl Bundle {
    pub fn build(dir: &Path) -> Result<Self> {
        let chart = Chart::load(dir)?;
        version_tag(&chart.version)?;
        let mut paths = Vec::new();
        files(dir, Path::new(""), &mut paths, 0)?;
        paths.sort();
        ensure!(
            paths.iter().any(|p| p == Path::new("values.yaml")),
            "Falta values.yaml"
        );
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
        let mut size = 0;
        for path in paths {
            let mut data = Vec::new();
            fs::File::open(dir.join(&path))?
                .take((LIMIT + 1) as u64)
                .read_to_end(&mut data)?;
            size += data.len();
            ensure!(size <= LIMIT, "Chart de más de 8 MiB");
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o644);
            h.set_size(data.len() as u64);
            h.set_cksum();
            tar.append_data(&mut h, Path::new(&chart.name).join(path), data.as_slice())?;
        }
        let archive = tar.into_inner()?.finish()?;
        ensure!(
            archive.len() <= LIMIT,
            "Archivo comprimido demasiado grande"
        );
        let config = serde_json::to_vec(&chart)?;
        let manifest = serde_json::to_vec(&json!({"schemaVersion":2,"mediaType":MANIFEST,
            "config":descriptor(CONFIG,&config),"layers":[descriptor(LAYER,&archive)]}))?;
        Ok(Self {
            chart,
            manifest,
            config,
            archive,
        })
    }
    pub fn reference(&self) -> String {
        digest(&self.manifest)
    }
    pub fn package(&self, out: &Path) -> Result<Value> {
        fs::create_dir_all(out)?;
        let path = out.join(format!("{}-{}.tgz", self.chart.name, self.chart.version));
        let mut file = tempfile::NamedTempFile::new_in(out)?;
        file.write_all(&self.archive)?;
        file.persist_noclobber(&path)
            .context("No se puede guardar el paquete sin sobrescribir")?;
        Ok(json!({"archive":path,"digest":self.reference(),"layerDigest":digest(&self.archive)}))
    }
}
fn unpack(data: &[u8], name: &str, version: &str, out: &Path, expected: &str) -> Result<PathBuf> {
    chart::name(name)?;
    let dest = out.join(name);
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "Ya existe {}",
        dest.display()
    );
    fs::create_dir_all(out)?;
    let tmp = tempfile::tempdir_in(out)?;
    let mut plain = Vec::new();
    let max = LIMIT + 2 * 1024 * 1024;
    GzDecoder::new(data)
        .take((max + 1) as u64)
        .read_to_end(&mut plain)?;
    ensure!(plain.len() <= max, "Tar demasiado grande");
    let mut archive = tar::Archive::new(plain.as_slice());
    for (i, entry) in archive.entries()?.enumerate() {
        let mut item = entry?;
        let path = item.path()?.into_owned();
        let rel = path.strip_prefix(name).context("Raíz del tar incorrecta")?;
        ensure!(
            i < 512 && item.header().entry_type().is_file() && allowed(rel),
            "Entrada de paquete no permitida"
        );
        let path = tmp.path().join(rel);
        fs::create_dir_all(path.parent().context("Ruta inválida")?)?;
        let mut f = fs::File::create_new(path)?;
        std::io::copy(&mut item, &mut f)?;
    }
    let b = Bundle::build(tmp.path())?;
    ensure!(
        b.chart.name == name && b.chart.version == version && b.reference() == expected,
        "Contenido o versión del chart incompatible"
    );
    fs::rename(tmp.path(), &dest)?;
    Ok(dest)
}

fn repository<'a>(target: &Target, uri: &'a str) -> Result<&'a str> {
    let prefix = format!(
        "oci://{}.dkr.ecr.{}.amazonaws.com/",
        target.account, target.region
    );
    let repo = uri
        .strip_prefix(&prefix)
        .context("Usa oci://CUENTA.dkr.ecr.REGIÓN.amazonaws.com/repositorio de este destino")?;
    ensure!(
        repo.len() <= 256 && regex::Regex::new(r"^[a-z0-9]+([._/-][a-z0-9]+)*$")?.is_match(repo),
        "Nombre de repositorio inválido"
    );
    Ok(repo)
}
pub async fn client(target: Target, env: &str) -> Result<Cloud> {
    let d = Destination::new(&target, env, "registry");
    Cloud::connect(target, d).await
}
impl Cloud {
    async fn layer(&self, repo: &str, data: &[u8]) -> Result<()> {
        let hash = digest(data);
        let rsp = self
            .ecr
            .batch_check_layer_availability()
            .repository_name(repo)
            .layer_digests(&hash)
            .send()
            .await?;
        if rsp.layers().iter().any(|l| {
            l.layer_availability()
                .is_some_and(|v| v.as_str() == "AVAILABLE")
        }) {
            return Ok(());
        }
        let init = self
            .ecr
            .initiate_layer_upload()
            .repository_name(repo)
            .send()
            .await?;
        let id = init.upload_id().context("ECR no inició la carga")?;
        let chunk = init
            .part_size()
            .unwrap_or(5 * 1024 * 1024)
            .clamp(5 * 1024 * 1024, 20 * 1024 * 1024) as usize;
        for (i, bytes) in data.chunks(chunk).enumerate() {
            let start = i * chunk;
            self.ecr
                .upload_layer_part()
                .repository_name(repo)
                .upload_id(id)
                .part_first_byte(start as i64)
                .part_last_byte((start + bytes.len() - 1) as i64)
                .layer_part_blob(Blob::new(bytes))
                .send()
                .await?;
        }
        match self
            .ecr
            .complete_layer_upload()
            .repository_name(repo)
            .upload_id(id)
            .layer_digests(hash)
            .send()
            .await
        {
            Ok(_) => Ok(()),
            Err(e)
                if e.as_service_error()
                    .is_some_and(|e| e.is_layer_already_exists_exception()) =>
            {
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }
    pub async fn push(&self, b: &Bundle, uri: &str) -> Result<Value> {
        let repo = repository(&self.target, uri)?;
        ensure!(
            repo.rsplit('/').next() == Some(&b.chart.name),
            "El repositorio debe terminar con el nombre del chart"
        );
        let tag = version_tag(&b.chart.version)?;
        let existing = self
            .ecr
            .batch_get_image()
            .repository_name(repo)
            .image_ids(ImageIdentifier::builder().image_tag(&tag).build())
            .send()
            .await?;
        if let Some(i) = existing.images().first() {
            ensure!(
                i.image_id().and_then(|id| id.image_digest()) == Some(&b.reference()),
                "La versión ya existe con otro digest"
            );
            return Ok(json!({"repository":uri,"tag":tag,"digest":b.reference(),"pushed":false}));
        }
        ensure!(
            existing.failures().iter().all(|f| f
                .failure_code()
                .is_some_and(|c| c.as_str() == "ImageNotFound")),
            "ECR no pudo comprobar la versión"
        );
        self.layer(repo, &b.config).await?;
        self.layer(repo, &b.archive).await?;
        self.ecr
            .put_image()
            .repository_name(repo)
            .image_tag(&tag)
            .image_manifest_media_type(MANIFEST)
            .image_manifest(std::str::from_utf8(&b.manifest)?)
            .image_digest(b.reference())
            .send()
            .await?;
        Ok(json!({"repository":uri,"tag":tag,"digest":b.reference(),"pushed":true}))
    }
    pub async fn pull(
        &self,
        uri: &str,
        version: &str,
        expected: Option<&str>,
        out: &Path,
    ) -> Result<Value> {
        let repo = repository(&self.target, uri)?;
        let tag = version_tag(version)?;
        let result = self
            .ecr
            .batch_get_image()
            .repository_name(repo)
            .image_ids(ImageIdentifier::builder().image_tag(&tag).build())
            .accepted_media_types(MANIFEST)
            .send()
            .await?;
        let image = result.images().first().context("Versión OCI ausente")?;
        let raw = image.image_manifest().context("Sin manifiesto OCI")?;
        let id = digest(raw.as_bytes());
        ensure!(
            Some(id.as_str()) == image.image_id().and_then(|i| i.image_digest())
                && expected.is_none_or(|v| v == id),
            "Digest OCI distinto del esperado"
        );
        let m: Value = serde_json::from_str(raw)?;
        ensure!(
            m["schemaVersion"] == 2
                && m["mediaType"] == MANIFEST
                && m["config"]["mediaType"] == CONFIG
                && m["layers"].as_array().is_some_and(|v| v.len() == 1)
                && m["layers"][0]["mediaType"] == LAYER,
            "Formato de chart OCI incompatible"
        );
        let l = &m["layers"][0];
        let hash = l["digest"].as_str().context("Falta digest de capa")?;
        let size = l["size"].as_u64().context("Falta tamaño")?;
        ensure!(
            size <= LIMIT as u64 && regex::Regex::new(r"^sha256:[a-f0-9]{64}$")?.is_match(hash),
            "Descriptor inválido"
        );
        let url = self
            .ecr
            .get_download_url_for_layer()
            .repository_name(repo)
            .layer_digest(hash)
            .send()
            .await?;
        let original = reqwest::Url::parse(url.download_url().context("Sin URL de descarga")?)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(60))
            .build()?;
        let req = if let Some(local) = &self.target.endpoint {
            let host = original
                .host_str()
                .context("Falta host del registro local")?;
            client
                .get(format!("{local}{}", original.path()))
                .header("host", host)
        } else {
            ensure!(original.scheme() == "https", "ECR requiere descarga HTTPS");
            client.get(original)
        };
        let mut r = req
            .send()
            .await
            .map_err(reqwest::Error::without_url)?
            .error_for_status()
            .map_err(reqwest::Error::without_url)?;
        let mut data = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(reqwest::Error::without_url)? {
            ensure!(
                data.len() + chunk.len() <= size as usize,
                "Capa OCI sobredimensionada"
            );
            data.extend_from_slice(&chunk);
        }
        ensure!(
            data.len() == size as usize && digest(&data) == hash,
            "Integridad de capa inválida"
        );
        let dest = unpack(&data, repo.rsplit('/').next().unwrap(), version, out, &id)?;
        Ok(json!({"project":dest,"version":version,"digest":id}))
    }
}
pub async fn dependencies(dir: &Path, chart: &Chart, config: &Path, env: &str) -> Result<Value> {
    let charts = dir.join("charts");
    ensure!(!charts.is_symlink(), "No se admiten enlaces en charts");
    let mut result = Vec::new();
    for dep in &chart.dependencies {
        let folder = charts.join(&dep.name);
        if !folder.try_exists()? {
            let Some(uri) = &dep.repository else {
                bail!("Falta la dependencia local {}", dep.name)
            };
            ensure!(
                uri.ends_with(&format!("/{}", dep.name)),
                "El repositorio debe identificar la dependencia"
            );
            let c = client(Target::load(config, env)?, env).await?;
            c.pull(uri, &dep.version, dep.digest.as_deref(), &charts)
                .await?;
        }
        dep.installed(dir)?;
        let b = Bundle::build(&folder)?;
        ensure!(
            dep.digest.as_ref().is_none_or(|d| *d == b.reference()),
            "El digest de {} ha cambiado",
            dep.name
        );
        result.push(json!({"name":dep.name,"version":dep.version,"digest":b.reference()}));
    }
    Ok(json!({"dependencies":result}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deterministic_chart_round_trip_without_destination_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let chart = tmp.path().join("tienda");
        chart::create(&chart, true).unwrap();
        let first = Bundle::build(&chart).unwrap();
        fs::write(chart.join("kramecs.yaml"), "private").unwrap();
        fs::write(chart.join("values-dev.local.yaml"), "private").unwrap();
        fs::write(chart.join(".env"), "private").unwrap();
        assert_eq!(first.archive, Bundle::build(&chart).unwrap().archive);
        let output = tmp.path().join("out");
        let path = unpack(
            &first.archive,
            "tienda",
            &first.chart.version,
            &output,
            &first.reference(),
        )
        .unwrap();
        assert!(!path.join("kramecs.yaml").exists() && !path.join(".env").exists());
        assert!(
            unpack(
                &first.archive,
                "tienda",
                &first.chart.version,
                &output,
                &first.reference()
            )
            .is_err()
        );
    }
    #[test]
    fn refuse_corrupt_packages_and_paths_outside_the_chart() {
        for name in [
            "/tmp/values.yaml",
            "../values.yaml",
            "templates/../x.yaml",
            "charts/../Chart.yaml",
            "kramecs.yaml",
            "templates/subdir/x.yaml",
        ] {
            assert!(!allowed(Path::new(name)), "{name}");
        }
        let tmp = tempfile::tempdir().unwrap();
        let b = Bundle::build(Path::new("examples/tienda")).unwrap();
        assert!(
            unpack(
                &b.archive,
                "tienda",
                &b.chart.version,
                tmp.path(),
                "sha256:incorrecto"
            )
            .is_err()
        );
        assert!(!tmp.path().join("tienda").exists());
    }
    #[test]
    fn registry_is_scoped_to_account_and_region() {
        let target = Target::load(Path::new("examples/tienda/kramecs.yaml"), "dev").unwrap();
        assert!(
            repository(
                &target,
                "oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/shop/tienda"
            )
            .is_ok()
        );
        assert!(
            repository(
                &target,
                "oci://999999999999.dkr.ecr.us-east-1.amazonaws.com/shop/tienda"
            )
            .is_err()
        );
        assert!(
            repository(
                &target,
                "oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/../tienda"
            )
            .is_err()
        );
    }
}
