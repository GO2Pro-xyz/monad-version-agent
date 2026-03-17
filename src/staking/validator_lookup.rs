use crate::errors::AppError;
use crate::keystore::recover::normalize_compressed_secp_pubkey;
use crate::staking::precompile_client::StakingPrecompileClient;

const DEFAULT_MAX_VALSET_PAGES: u64 = 10_000;

#[derive(Debug, Clone)]
pub struct ValidatorLookupService {
    client: StakingPrecompileClient,
    max_pages: u64,
}

impl ValidatorLookupService {
    pub fn new(client: StakingPrecompileClient) -> Self {
        Self {
            client,
            max_pages: DEFAULT_MAX_VALSET_PAGES,
        }
    }

    pub fn validate_mapping(&self, validator_id: u64, secp_pubkey: &str) -> Result<bool, AppError> {
        let expected = normalize_compressed_secp_pubkey(secp_pubkey)?;
        let validator = self.client.get_validator(validator_id)?;
        Ok(normalize_for_compare(&validator.secp_pubkey) == normalize_for_compare(&expected))
    }

    pub fn resolve_validator_id(
        &self,
        secp_pubkey: &str,
        cached_validator_id: Option<u64>,
    ) -> Result<u64, AppError> {
        let expected = normalize_compressed_secp_pubkey(secp_pubkey)?;

        if let Some(candidate_id) = cached_validator_id {
            if self.validate_mapping(candidate_id, &expected)? {
                return Ok(candidate_id);
            }
        }

        let mut page_index = 0u64;
        let mut page_count = 0u64;
        loop {
            if page_count >= self.max_pages {
                return Err(AppError::ValidatorMappingNotFound {
                    secp_pubkey: expected,
                });
            }

            let page = self.client.get_consensus_valset(page_index)?;
            for validator_id in page.validator_ids {
                if self.validate_mapping(validator_id, &expected)? {
                    return Ok(validator_id);
                }
            }

            page_count += 1;
            if page.is_done {
                break;
            }
            if page.next_index == page_index {
                return Err(AppError::AbiDecode(
                    "valset pagination returned repeated next_index".to_string(),
                ));
            }
            page_index = page.next_index;
        }

        Err(AppError::ValidatorMappingNotFound {
            secp_pubkey: expected,
        })
    }
}

fn normalize_for_compare(value: &str) -> String {
    value.trim().trim_start_matches("0x").to_ascii_lowercase()
}
