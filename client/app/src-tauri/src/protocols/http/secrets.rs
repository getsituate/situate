// Keep the longest suffix that could still become a token. Prefix links let
// overlapping matches span arbitrarily many frames without rescanning old bytes.
#[derive(Clone)]
pub(in super::super) struct Secret {
    bytes: Vec<u8>,
    prefix: Vec<usize>,
    matched: usize,
}

impl Secret {
    pub(in super::super) fn new(token: String) -> Self {
        let bytes = token.into_bytes();
        let mut prefix = vec![0; bytes.len()];
        for i in 1..bytes.len() {
            prefix[i] = advance(&bytes, &prefix, prefix[i - 1], bytes[i]);
        }
        Self {
            bytes,
            prefix,
            matched: 0,
        }
    }

    pub(in super::super) fn scan(&mut self, chunk: &[u8]) -> Option<usize> {
        for &byte in chunk {
            self.matched = advance(&self.bytes, &self.prefix, self.matched, byte);
            if self.matched == self.bytes.len() {
                return None;
            }
        }
        Some(self.matched)
    }
}

fn advance(bytes: &[u8], prefix: &[usize], mut matched: usize, byte: u8) -> usize {
    while matched > 0 && bytes[matched] != byte {
        matched = prefix[matched - 1];
    }
    matched + usize::from(bytes[matched] == byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withholds_only_viable_prefixes_across_fragment_boundaries() {
        let mut secret = Secret::new("ababac".into());
        assert_eq!(secret.scan(b"safe:ababa"), Some(5));
        assert_eq!(secret.scan(b"ba"), Some(5));
        assert_eq!(secret.scan(b"x"), Some(0));
        for (i, byte) in b"ababa".iter().enumerate() {
            assert_eq!(secret.scan(&[*byte]), Some(i + 1));
        }
        assert_eq!(secret.scan(b"c."), None);
    }
}
