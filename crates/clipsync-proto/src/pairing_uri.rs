use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use url::Url;

use crate::{crypto::MasterKey, error::ProtoError};

#[derive(Clone)]
pub struct PairingUri {
    pub master_key: MasterKey,
    pub relay_url: String,
    pub device_name: String,
    pub lan_addr: Option<String>,
    pub cert_fp: Option<String>,
}

impl PairingUri {
    pub fn to_uri(&self) -> String {
        let mut url = Url::parse("clipsync://pair").expect("static valid url");
        let k_b64 = URL_SAFE_NO_PAD.encode(self.master_key.0);
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("v", "1")
                .append_pair("k", &k_b64)
                .append_pair("r", &self.relay_url)
                .append_pair("n", &self.device_name);
            if let Some(lan) = &self.lan_addr {
                qp.append_pair("l", lan);
            }
            if let Some(fp) = &self.cert_fp {
                qp.append_pair("fp", fp);
            }
        }
        url.to_string()
    }

    pub fn from_uri(raw: &str) -> Result<Self, ProtoError> {
        let url = Url::parse(raw).map_err(|e| ProtoError::InvalidPairingUri(e.to_string()))?;
        if url.scheme() != "clipsync" || url.host_str() != Some("pair") {
            return Err(ProtoError::InvalidPairingUri(
                "unexpected scheme or host".into(),
            ));
        }

        let mut version = None;
        let mut key_b64 = None;
        let mut relay_url = None;
        let mut device_name = None;
        let mut lan_addr = None;
        let mut cert_fp = None;

        for (k, v) in url.query_pairs() {
            match k.as_ref() {
                "v" => version = Some(v.into_owned()),
                "k" => key_b64 = Some(v.into_owned()),
                "r" => relay_url = Some(v.into_owned()),
                "n" => device_name = Some(v.into_owned()),
                "l" => lan_addr = Some(v.into_owned()),
                "fp" => cert_fp = Some(v.into_owned()),
                _ => {}
            }
        }

        if version.as_deref() != Some("1") {
            return Err(ProtoError::InvalidPairingUri(
                "unsupported pairing uri version".into(),
            ));
        }

        let key_str = key_b64.ok_or_else(|| ProtoError::InvalidPairingUri("missing k".into()))?;
        let key_bytes = URL_SAFE_NO_PAD
            .decode(key_str)
            .map_err(|e| ProtoError::InvalidPairingUri(e.to_string()))?;
        let master_key = MasterKey::from_slice(&key_bytes)?;

        Ok(Self {
            master_key,
            relay_url: relay_url
                .ok_or_else(|| ProtoError::InvalidPairingUri("missing r".into()))?,
            device_name: device_name.unwrap_or_else(|| "ClipSync Peer".into()),
            lan_addr,
            cert_fp,
        })
    }
}
