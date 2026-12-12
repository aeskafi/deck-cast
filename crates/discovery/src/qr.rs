use deckcast_protocol::ConnectionUri;
use qrcode::{Color, QrCode};

#[derive(Debug, Clone)]
pub struct QrMatrix {
    pub size: usize,
    /// Row-major booleans: `true` = dark module.
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules.get(y * self.size + x).copied().unwrap_or(false)
    }
}

pub fn generate_qr_matrix(uri: &ConnectionUri) -> Result<QrMatrix, String> {
    let encoded = uri.to_uri_string();
    let code = QrCode::new(encoded.as_bytes()).map_err(|e| e.to_string())?;
    let width = code.width();
    let mut modules = Vec::with_capacity(width * width);
    for y in 0..width {
        for x in 0..width {
            modules.push(code[(x, y)] == Color::Dark);
        }
    }
    Ok(QrMatrix {
        size: width,
        modules,
    })
}

pub fn render_qr_ascii(uri: &ConnectionUri) -> Result<String, String> {
    let encoded = uri.to_uri_string();
    let code = QrCode::new(encoded.as_bytes()).map_err(|e| e.to_string())?;
    let rendered = code
        .render::<char>()
        .dark_color('█')
        .light_color(' ')
        .quiet_zone(true)
        .module_dimensions(2, 1)
        .build();
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_non_empty_qr_matrix() {
        let uri = ConnectionUri {
            host: "192.168.1.42".into(),
            port: 53317,
            pin: Some("654321".into()),
            name: Some("steamdeck".into()),
        };
        let matrix = generate_qr_matrix(&uri).unwrap();
        assert!(matrix.size >= 21);
        assert_eq!(matrix.modules.len(), matrix.size * matrix.size);
        let ascii = render_qr_ascii(&uri).unwrap();
        assert!(ascii.contains('█'));
    }
}
