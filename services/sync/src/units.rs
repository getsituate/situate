use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest as _, Sha256};

use crate::{Error, Result, Session, Store, check_grant, check_id};

pub type Digest = [u8; 32];

const MAX_UNIT_BYTES: usize = 8 * 1024 * 1024;
const MAX_UNITS_PER_ACCOUNT: i64 = 65_536;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitInfo {
    pub byte_length: usize,
    pub digest: Digest,
}

#[derive(Clone, Copy, Debug)]
pub struct StagedUnit<'a> {
    pub id: &'a str,
    pub info: UnitInfo,
    pub ciphertext: &'a [u8],
}

impl Store {
    pub fn stage_unit(
        &mut self,
        session: &Session,
        copy: &str,
        unit: StagedUnit<'_>,
    ) -> Result<()> {
        check_id(copy)?;
        check_id(unit.id)?;
        validate_length(unit.info, unit.ciphertext)?;
        if digest(unit.ciphertext) != unit.info.digest {
            return Err(Error::Invalid("ciphertext digest"));
        }
        let limits = self.limits;
        let tx = self.write()?;
        check_grant(&tx, session, copy)?;
        let same_bytes = tx
            .query_row(
                "SELECT byte_length = ?3 AND digest = ?4 AND ciphertext = ?5
             FROM units WHERE copy_id = ?1 AND id = ?2",
                params![
                    copy,
                    unit.id,
                    unit.info.byte_length,
                    unit.info.digest,
                    unit.ciphertext
                ],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if let Some(same_bytes) = same_bytes {
            return if same_bytes {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let (count, total, staged): (i64, i64, i64) = tx.query_row(
            "SELECT count(*), coalesce(sum(u.byte_length), 0),
                    coalesce(sum(CASE WHEN u.retained = 0 THEN u.byte_length ELSE 0 END), 0)
             FROM copies c JOIN units u ON u.copy_id = c.id WHERE c.account_id = ?1",
            [&session.account],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let length = unit.info.byte_length as i64;
        if count >= MAX_UNITS_PER_ACCOUNT || total + length > limits.account_bytes {
            return Err(Error::Capacity("account ciphertext"));
        }
        if staged + length > limits.staging_bytes {
            return Err(Error::Capacity("staged ciphertext"));
        }
        tx.execute(
            "INSERT INTO units VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![copy, unit.id, length, unit.info.digest, unit.ciphertext],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn unit_info(
        &mut self,
        session: &Session,
        copy: &str,
        unit_id: &str,
    ) -> Result<Option<UnitInfo>> {
        check_id(copy)?;
        check_id(unit_id)?;
        let tx = self.db.transaction()?;
        check_grant(&tx, session, copy)?;
        Ok(tx
            .query_row(
                "SELECT byte_length, digest FROM units WHERE copy_id = ?1 AND id = ?2",
                params![copy, unit_id],
                |row| {
                    Ok(UnitInfo {
                        byte_length: row.get(0)?,
                        digest: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn read_unit(
        &mut self,
        session: &Session,
        copy: &str,
        unit_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        check_id(copy)?;
        check_id(unit_id)?;
        let tx = self.db.transaction()?;
        check_grant(&tx, session, copy)?;
        read_verified_unit(&tx, copy, unit_id, true)
    }
}

pub(crate) fn read_verified_unit(
    tx: &Transaction<'_>,
    copy: &str,
    unit_id: &str,
    retained: bool,
) -> Result<Option<Vec<u8>>> {
    let unit: Option<(Digest, Option<Vec<u8>>)> = tx.prepare_cached(
        "SELECT digest, CASE WHEN byte_length BETWEEN 1 AND ?4 AND length(ciphertext) = byte_length
                                THEN ciphertext END
         FROM units WHERE copy_id = ?1 AND id = ?2 AND retained = ?3",
    )?.query_row(
        params![copy, unit_id, retained, MAX_UNIT_BYTES],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((expected_digest, ciphertext)) = unit else {
        return Ok(None);
    };
    let ciphertext = ciphertext.ok_or(Error::CorruptData)?;
    if digest(&ciphertext) != expected_digest {
        return Err(Error::CorruptData);
    }
    Ok(Some(ciphertext))
}

fn validate_length(info: UnitInfo, ciphertext: &[u8]) -> Result<()> {
    if info.byte_length == 0
        || info.byte_length > MAX_UNIT_BYTES
        || info.byte_length != ciphertext.len()
    {
        return Err(Error::Invalid("ciphertext length"));
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
