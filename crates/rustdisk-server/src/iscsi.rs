//! iSCSI Basic Header Segment framing and bounded PDU decoding.
//!
//! This module handles framing only. Login negotiation and the restricted
//! loopback TCP session live in separate modules. Digests and task management
//! remain unsupported by the current prototype.

/// iSCSI Basic Header Segment length in bytes.
pub const BHS_LENGTH: usize = 48;

/// One decoded iSCSI Protocol Data Unit without negotiated digests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IscsiPdu {
    header: [u8; BHS_LENGTH],
    additional_header: Vec<u8>,
    data_segment: Vec<u8>,
}

impl IscsiPdu {
    /// Creates a PDU with the supplied opcode and an otherwise zeroed header.
    #[must_use]
    pub const fn new(opcode: u8) -> Self {
        let mut header = [0_u8; BHS_LENGTH];
        header[0] = opcode;
        Self {
            header,
            additional_header: Vec::new(),
            data_segment: Vec::new(),
        }
    }

    /// Returns the 48-byte Basic Header Segment.
    #[must_use]
    pub const fn header(&self) -> &[u8; BHS_LENGTH] {
        &self.header
    }

    /// Returns mutable access to the Basic Header Segment.
    pub fn header_mut(&mut self) -> &mut [u8; BHS_LENGTH] {
        &mut self.header
    }

    /// Returns the Additional Header Segment bytes.
    #[must_use]
    pub fn additional_header(&self) -> &[u8] {
        &self.additional_header
    }

    /// Replaces the Additional Header Segment.
    pub fn set_additional_header(&mut self, bytes: Vec<u8>) {
        self.additional_header = bytes;
    }

    /// Returns the data segment bytes.
    #[must_use]
    pub fn data_segment(&self) -> &[u8] {
        &self.data_segment
    }

    /// Replaces the data segment.
    pub fn set_data_segment(&mut self, bytes: Vec<u8>) {
        self.data_segment = bytes;
    }

    /// Encodes the PDU with updated AHS/data lengths and zero padding.
    pub fn encode(&self) -> Result<Vec<u8>, PduError> {
        if self.additional_header.len() % 4 != 0 {
            return Err(PduError::AhsLengthUnaligned);
        }
        let ahs_words = self.additional_header.len() / 4;
        let ahs_words = u8::try_from(ahs_words).map_err(|_| PduError::AhsTooLong)?;
        let data_length =
            u32::try_from(self.data_segment.len()).map_err(|_| PduError::DataSegmentTooLarge)?;
        if data_length > 0x00FF_FFFF {
            return Err(PduError::DataSegmentTooLarge);
        }

        let padding = padding_length(self.data_segment.len());
        let total = BHS_LENGTH
            .checked_add(self.additional_header.len())
            .and_then(|length| length.checked_add(self.data_segment.len()))
            .and_then(|length| length.checked_add(padding))
            .ok_or(PduError::LengthOverflow)?;
        let mut output = Vec::with_capacity(total);
        let mut header = self.header;
        header[4] = ahs_words;
        header[5] = ((data_length >> 16) & 0xFF) as u8;
        header[6] = ((data_length >> 8) & 0xFF) as u8;
        header[7] = (data_length & 0xFF) as u8;
        output.extend_from_slice(&header);
        output.extend_from_slice(&self.additional_header);
        output.extend_from_slice(&self.data_segment);
        output.resize(total, 0);
        Ok(output)
    }
}

/// PDU framing and validation failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PduError {
    /// The supplied AHS is not a multiple of four bytes.
    AhsLengthUnaligned,
    /// AHS length cannot be represented in the BHS field.
    AhsTooLong,
    /// Data segment exceeds the 24-bit iSCSI length field.
    DataSegmentTooLarge,
    /// PDU length arithmetic overflowed.
    LengthOverflow,
    /// Data segment exceeds the configured receive limit.
    ReceiveLimitExceeded {
        /// Declared data segment length.
        declared: usize,
        /// Configured maximum data segment length.
        maximum: usize,
    },
    /// Non-zero bytes were found in the alignment padding.
    InvalidPadding,
    /// The bounded stream buffer could not make progress on a full buffer.
    ReceiveBufferExceeded,
}

/// Decodes one PDU from the beginning of a TCP byte stream.
///
/// Returns None when more bytes are needed. On success, the second tuple
/// member is the number of bytes consumed, allowing callers to retain any
/// coalesced following PDU. Digest bytes are not supported by this framing
/// profile and must not be negotiated by a future session layer.
pub fn decode_pdu(
    input: &[u8],
    maximum_data_segment_length: usize,
) -> Result<Option<(IscsiPdu, usize)>, PduError> {
    if input.len() < BHS_LENGTH {
        return Ok(None);
    }

    let mut header = [0_u8; BHS_LENGTH];
    header.copy_from_slice(&input[..BHS_LENGTH]);
    let additional_header_length = usize::from(header[4]) * 4;
    let data_length =
        (usize::from(header[5]) << 16) | (usize::from(header[6]) << 8) | usize::from(header[7]);

    if data_length > maximum_data_segment_length {
        return Err(PduError::ReceiveLimitExceeded {
            declared: data_length,
            maximum: maximum_data_segment_length,
        });
    }

    let padding = padding_length(data_length);
    let total_length = BHS_LENGTH
        .checked_add(additional_header_length)
        .and_then(|length| length.checked_add(data_length))
        .and_then(|length| length.checked_add(padding))
        .ok_or(PduError::LengthOverflow)?;
    if input.len() < total_length {
        return Ok(None);
    }

    let ahs_start = BHS_LENGTH;
    let data_start = ahs_start + additional_header_length;
    let padding_start = data_start + data_length;
    if input[padding_start..total_length]
        .iter()
        .any(|byte| *byte != 0)
    {
        return Err(PduError::InvalidPadding);
    }

    Ok(Some((
        IscsiPdu {
            header,
            additional_header: input[ahs_start..data_start].to_vec(),
            data_segment: input[data_start..padding_start].to_vec(),
        },
        total_length,
    )))
}

/// Bounded incremental decoder for fragmented and coalesced TCP reads.
pub struct IscsiStreamDecoder {
    buffer: Vec<u8>,
    maximum_data_segment_length: usize,
    maximum_buffered_bytes: usize,
}

impl IscsiStreamDecoder {
    /// Creates a decoder with a maximum data-segment length.
    pub fn new(maximum_data_segment_length: usize) -> Result<Self, PduError> {
        if maximum_data_segment_length > 0x00FF_FFFF {
            return Err(PduError::DataSegmentTooLarge);
        }
        let maximum_buffered_bytes = BHS_LENGTH
            .checked_add(255 * 4)
            .and_then(|length| length.checked_add(maximum_data_segment_length))
            .and_then(|length| length.checked_add(3))
            .ok_or(PduError::LengthOverflow)?;
        Ok(Self {
            buffer: Vec::new(),
            maximum_data_segment_length,
            maximum_buffered_bytes,
        })
    }

    /// Appends bytes and returns every complete PDU now available.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<IscsiPdu>, PduError> {
        let mut decoded = Vec::new();
        let mut offset = 0;

        while offset < bytes.len() {
            self.decode_available(&mut decoded)?;
            let available = self
                .maximum_buffered_bytes
                .saturating_sub(self.buffer.len());
            if available == 0 {
                return Err(PduError::ReceiveBufferExceeded);
            }
            let take = available.min(bytes.len() - offset);
            self.buffer.extend_from_slice(&bytes[offset..offset + take]);
            offset += take;
        }

        self.decode_available(&mut decoded)?;
        Ok(decoded)
    }

    /// Returns the number of bytes retained for an incomplete PDU.
    #[must_use]
    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    fn decode_available(&mut self, output: &mut Vec<IscsiPdu>) -> Result<(), PduError> {
        while let Some((pdu, consumed)) =
            decode_pdu(&self.buffer, self.maximum_data_segment_length)?
        {
            self.buffer.drain(..consumed);
            output.push(pdu);
        }
        Ok(())
    }
}

fn padding_length(data_length: usize) -> usize {
    (4 - (data_length % 4)) % 4
}

#[cfg(test)]
mod tests {
    use super::{IscsiPdu, PduError, decode_pdu};

    #[test]
    fn round_trips_header_ahs_and_padded_data() {
        let mut pdu = IscsiPdu::new(0x01);
        pdu.header_mut()[1] = 0x80;
        pdu.set_additional_header(vec![1, 2, 3, 4]);
        pdu.set_data_segment(vec![9, 8, 7, 6, 5]);

        let encoded = pdu.encode().expect("encode PDU");
        let (decoded, consumed) = decode_pdu(&encoded, 1024)
            .expect("decode PDU")
            .expect("complete PDU");

        assert_eq!(decoded.header()[0], 0x01);
        assert_eq!(decoded.header()[1], 0x80);
        assert_eq!(decoded.additional_header(), &[1, 2, 3, 4]);
        assert_eq!(decoded.data_segment(), &[9, 8, 7, 6, 5]);
        assert_eq!(consumed, encoded.len());
    }

    #[test]
    fn reports_incomplete_fragment_without_consuming_bytes() {
        let mut pdu = IscsiPdu::new(0x04);
        pdu.set_data_segment(vec![0x41; 17]);
        let encoded = pdu.encode().expect("encode PDU");

        assert_eq!(decode_pdu(&encoded[..20], 1024), Ok(None));
        assert_eq!(decode_pdu(&encoded[..encoded.len() - 1], 1024), Ok(None));
    }

    #[test]
    fn decodes_one_pdu_from_a_coalesced_stream() {
        let first = IscsiPdu::new(0x00).encode().expect("encode first");
        let mut second_pdu = IscsiPdu::new(0x01);
        second_pdu.set_data_segment(vec![0xAB; 3]);
        let second = second_pdu.encode().expect("encode second");
        let stream = [first.as_slice(), second.as_slice()].concat();

        let (decoded_first, first_length) = decode_pdu(&stream, 1024)
            .expect("decode first")
            .expect("first complete");
        assert_eq!(decoded_first.header()[0], 0x00);
        let (decoded_second, second_length) = decode_pdu(&stream[first_length..], 1024)
            .expect("decode second")
            .expect("second complete");
        assert_eq!(decoded_second.data_segment(), &[0xAB; 3]);
        assert_eq!(first_length + second_length, stream.len());
    }

    #[test]
    fn rejects_data_segment_above_configured_receive_limit() {
        let mut pdu = IscsiPdu::new(0x01);
        pdu.set_data_segment(vec![0; 8]);
        let encoded = pdu.encode().expect("encode PDU");

        assert_eq!(
            decode_pdu(&encoded, 7),
            Err(PduError::ReceiveLimitExceeded {
                declared: 8,
                maximum: 7,
            })
        );
    }

    #[test]
    fn rejects_nonzero_alignment_padding() {
        let mut pdu = IscsiPdu::new(0x01);
        pdu.set_data_segment(vec![1, 2, 3]);
        let mut encoded = pdu.encode().expect("encode PDU");
        *encoded.last_mut().expect("padding byte") = 1;

        assert_eq!(decode_pdu(&encoded, 1024), Err(PduError::InvalidPadding));
    }

    #[test]
    fn incremental_decoder_handles_fragmented_tcp_reads() {
        let mut pdu = IscsiPdu::new(0x01);
        pdu.set_data_segment(vec![0x5A; 17]);
        let encoded = pdu.encode().expect("encode PDU");
        let mut decoder = super::IscsiStreamDecoder::new(1024).expect("create decoder");

        assert!(
            decoder
                .push(&encoded[..13])
                .expect("first fragment")
                .is_empty()
        );
        assert_eq!(decoder.buffered_len(), 13);
        let decoded = decoder.push(&encoded[13..]).expect("remaining fragment");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].data_segment(), &[0x5A; 17]);
        assert_eq!(decoder.buffered_len(), 0);
    }

    #[test]
    fn incremental_decoder_returns_all_coalesced_pdus() {
        let first = IscsiPdu::new(0x00).encode().expect("encode first");
        let second = IscsiPdu::new(0x01).encode().expect("encode second");
        let stream = [first.as_slice(), second.as_slice()].concat();
        let mut decoder = super::IscsiStreamDecoder::new(1024).expect("create decoder");

        let decoded = decoder.push(&stream).expect("decode stream");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].header()[0], 0x00);
        assert_eq!(decoded[1].header()[0], 0x01);
    }

    #[test]
    fn rejects_unaligned_ahs_on_encode() {
        let mut pdu = IscsiPdu::new(0x01);
        pdu.set_additional_header(vec![1, 2, 3]);
        assert_eq!(pdu.encode(), Err(PduError::AhsLengthUnaligned));
    }
}
