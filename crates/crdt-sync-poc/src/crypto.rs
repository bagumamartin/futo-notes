//! PROTOTYPE crypto stub — XOR keystream, NOT real encryption. It exists so the
//! server type can only ever see ciphertext, proving the E2EE shape structurally.
//! The real system uses the AEAD in futo-notes-core.

pub type Key = u64;

pub fn seal(key: Key, plaintext: &[u8]) -> Vec<u8> {
    xor(key, plaintext)
}

pub fn open(key: Key, ciphertext: &[u8]) -> Vec<u8> {
    xor(key, ciphertext)
}

fn xor(key: Key, data: &[u8]) -> Vec<u8> {
    // splitmix64 keystream
    let mut state = key;
    let mut out = Vec::with_capacity(data.len());
    let mut ks = [0u8; 8];
    for (i, b) in data.iter().enumerate() {
        if i % 8 == 0 {
            state = state.wrapping_add(0x9E3779B97F4A7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
            ks = (z ^ (z >> 31)).to_le_bytes();
        }
        out.push(b ^ ks[i % 8]);
    }
    out
}
