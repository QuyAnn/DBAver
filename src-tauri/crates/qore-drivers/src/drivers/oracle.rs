// SPDX-License-Identifier: Apache-2.0

//! Oracle Thin driver for Oracle Database 12.1 and later.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::Read;
use std::net::Ipv6Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oracledb::{Config, Connection, ErrorKind, Lob, OracleNumber, OracleTimestamp, ToDbValue};
use qore_core::error::{EngineError, EngineResult};
use qore_core::traits::DataEngine;
use qore_core::types::{
    Collection, CollectionList, CollectionListOptions, CollectionType, ColumnInfo,
    ConnectionConfig, FilterOperator, Namespace, OrderingGuarantee, PaginatedQueryResult, QueryId,
    QueryResult, Row, RowData, SearchMode, SessionId, SortDirection, TableColumn,
    TableQueryOptions, TableSchema, Value,
};
use qore_sql::safety::query_is_mutation;
use sqlparser::{ast::Statement, dialect::GenericDialect, parser::Parser};
use tokio::task::spawn_blocking;

const IO_TIMEOUT: Duration = Duration::from_secs(30);
const QUERY_ROW_LIMIT: usize = 10_000;
const LOB_BYTE_LIMIT: usize = 256 * 1024;
const RESULT_BYTE_LIMIT: usize = 32 * 1024 * 1024;
const COLUMN_LOOKUP: &str = "SELECT COLUMN_NAME, DATA_TYPE, NULLABLE FROM ALL_TAB_COLUMNS
    WHERE OWNER = :1 AND TABLE_NAME = :2 ORDER BY COLUMN_ID";
const OBJECTS: &str = "FROM (
    SELECT OBJECT_NAME, CASE
        WHEN MAX(CASE WHEN OBJECT_TYPE = 'MATERIALIZED VIEW' THEN 1 ELSE 0 END) = 1 THEN 'MATERIALIZED VIEW'
        ELSE MAX(OBJECT_TYPE) END AS OBJECT_TYPE
    FROM ALL_OBJECTS WHERE OWNER = :1 AND SUBOBJECT_NAME IS NULL
        AND OBJECT_TYPE IN ('TABLE','VIEW','MATERIALIZED VIEW')
        AND OBJECT_NAME NOT LIKE 'BIN$%' AND LOWER(OBJECT_NAME) LIKE :2 ESCAPE '\\'
    GROUP BY OBJECT_NAME
)";

struct OracleSession {
    service: String,
    connection: Connection,
    usable: Cell<bool>,
}

#[derive(Default)]
pub struct OracleDriver {
    sessions: Mutex<HashMap<SessionId, Arc<Mutex<OracleSession>>>>,
}

type Bind = Box<dyn ToDbValue>;

impl OracleDriver {
    async fn with_session<T: Send + 'static>(
        &self,
        id: SessionId,
        f: impl FnOnce(&OracleSession) -> EngineResult<T> + Send + 'static,
    ) -> EngineResult<T> {
        let session = self
            .sessions
            .lock()
            .map_err(|_| lock_error())?
            .get(&id)
            .cloned()
            .ok_or_else(|| EngineError::session_not_found(id.0.to_string()))?;
        blocking(move || {
            let session = session.lock().map_err(|_| lock_error())?;
            if !session.usable.get() {
                return Err(reconnect_required());
            }
            f(&session)
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> EngineResult<T> + Send + 'static,
) -> EngineResult<T> {
    spawn_blocking(work)
        .await
        .map_err(|_| EngineError::internal("Oracle worker stopped"))?
}

fn lock_error() -> EngineError {
    EngineError::internal("Oracle session lock is unavailable")
}

fn reconnect_required() -> EngineError {
    EngineError::connection_failed(
        "Oracle transaction outcome could not be verified. Reconnect and check the row before retrying.",
    )
}

fn connection_error(error: oracledb::Error) -> EngineError {
    // Never format connect descriptors, auth responses or credentials.
    match error.kind() {
        ErrorKind::DbError(db) if db.code() == 1017 => {
            EngineError::auth_failed("Oracle rejected the username or password (ORA-01017)")
        }
        ErrorKind::DbError(db) => EngineError::connection_failed(format!(
            "Oracle rejected the connection (ORA-{:05})",
            db.code()
        )),
        _ => EngineError::connection_failed(
            "Oracle connection failed. Check host, listener port, service name, and TLS settings.",
        ),
    }
}

fn query_error(error: oracledb::Error) -> EngineError {
    EngineError::execution_error(error.to_string())
}

fn service_name(config: &ConnectionConfig) -> EngineResult<&str> {
    config
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-$".contains(&c))
        })
        .ok_or_else(|| {
            EngineError::validation("Enter an Oracle service name (for example FREEPDB1)")
        })
}

fn descriptor(config: &ConnectionConfig) -> EngineResult<String> {
    let service = service_name(config)?;
    let host = config.host.trim();
    let ip = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let host = if ip.parse::<Ipv6Addr>().is_ok() {
        format!("[{ip}]")
    } else if !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
    {
        host.to_owned()
    } else {
        return Err(EngineError::validation(
            "Enter an Oracle hostname or IP address",
        ));
    };
    if config.port == 0 || config.username.trim().is_empty() || config.password.is_empty() {
        return Err(EngineError::validation(
            "Oracle requires a listener port, username and password",
        ));
    }
    if config.ssh_tunnel.is_some()
        || config.proxy.is_some()
        || config.ssl_ca_cert.is_some()
        || config.ssl_client_cert.is_some()
        || config.ssl_client_key.is_some()
        || config
            .ssl_mode
            .as_deref()
            .is_some_and(|mode| !mode.is_empty() && mode != "verify-full")
    {
        return Err(EngineError::not_supported(
            "Oracle supports direct TCP or verified TCPS without custom certificates in this build",
        ));
    }
    let protocol = if config.ssl { "tcps" } else { "tcp" };
    Ok(format!("{protocol}://{host}:{}/{service}", config.port))
}

fn open_connection(config: ConnectionConfig) -> EngineResult<OracleSession> {
    let service = service_name(&config)?.to_string();
    let connect_string = descriptor(&config)?;
    let oracle_config = Config::default()
        .set_credentials(config.username.trim(), &config.password)
        .set_transport_connect_timeout(Some(IO_TIMEOUT))
        .set_connect_string(&connect_string)
        .map_err(connection_error)?;
    let connection = oracledb::connect(oracle_config).map_err(connection_error)?;
    connection
        .set_call_timeout(Some(IO_TIMEOUT))
        .map_err(connection_error)?;
    connection.ping().map_err(connection_error)?;
    Ok(OracleSession {
        service,
        connection,
        usable: Cell::new(true),
    })
}

fn owner(namespace: &Namespace) -> EngineResult<&str> {
    namespace
        .schema
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| EngineError::validation("Select an Oracle schema"))
}

fn identifier(name: &str) -> EngineResult<String> {
    oracledb::enquote_name(name, false)
        .map_err(|_| EngineError::validation("Invalid Oracle identifier"))
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn decode_lob(mut lob: Lob, binary: bool) -> EngineResult<Value> {
    let mut bytes = Vec::new();
    let mut block = [0u8; 8192];
    loop {
        let len = lob
            .read(&mut block)
            .map_err(|_| EngineError::execution_error("Unable to read Oracle LOB"))?;
        if len == 0 {
            break;
        }
        if bytes.len() + len > LOB_BYTE_LIMIT {
            return Err(EngineError::not_supported(
                "An Oracle LOB exceeded 256 KiB. Select fewer columns or use DBMS_LOB.SUBSTR for a bounded preview.",
            ));
        }
        bytes.extend_from_slice(&block[..len]);
    }
    if binary {
        Ok(Value::Bytes(bytes))
    } else {
        String::from_utf8(bytes)
            .map(Value::Text)
            .map_err(|_| EngineError::execution_error("Oracle returned a non-UTF-8 CLOB"))
    }
}

fn decode_row(mut row: oracledb::Row) -> EngineResult<Row> {
    let values = (0..row.columns().len())
        .map(|idx| {
            let typ = row.columns()[idx].db_type();
            let result = if typ == oracledb::DB_TYPE_NUMBER {
                row.get::<Option<OracleNumber>>(idx).map(|value| {
                    value.map(|number| {
                        let exact = number.to_string();
                        exact
                            .parse::<i64>()
                            .map(Value::Int)
                            .unwrap_or(Value::Text(exact))
                    })
                })
            } else if typ == oracledb::DB_TYPE_BINARY_FLOAT
                || typ == oracledb::DB_TYPE_BINARY_DOUBLE
            {
                row.get::<Option<f64>>(idx).map(|value| {
                    value.map(|n| {
                        if n.is_finite() {
                            Value::Float(n)
                        } else {
                            Value::Text(n.to_string())
                        }
                    })
                })
            } else if typ == oracledb::DB_TYPE_BOOLEAN {
                row.get::<Option<bool>>(idx)
                    .map(|value| value.map(Value::Bool))
            } else if [
                oracledb::DB_TYPE_DATE,
                oracledb::DB_TYPE_TIMESTAMP,
                oracledb::DB_TYPE_TIMESTAMP_TZ,
                oracledb::DB_TYPE_TIMESTAMP_LTZ,
            ]
            .contains(&typ)
            {
                row.get::<Option<OracleTimestamp>>(idx)
                    .map(|value| value.map(|t| Value::Text(t.to_string())))
            } else if [oracledb::DB_TYPE_RAW, oracledb::DB_TYPE_LONG_RAW].contains(&typ) {
                row.get::<Option<Vec<u8>>>(idx)
                    .map(|value| value.map(Value::Bytes))
            } else if [
                oracledb::DB_TYPE_BLOB,
                oracledb::DB_TYPE_CLOB,
                oracledb::DB_TYPE_NCLOB,
            ]
            .contains(&typ)
            {
                return row
                    .take::<Option<Lob>>(idx)
                    .map_err(query_error)?
                    .map(|lob| decode_lob(lob, typ == oracledb::DB_TYPE_BLOB))
                    .transpose()
                    .map(|value| value.unwrap_or(Value::Null));
            } else if typ == oracledb::DB_TYPE_INTERVAL_DS {
                row.get::<Option<oracledb::OracleIntervalDS>>(idx)
                    .map(|v| v.map(|x| Value::Text(x.to_string())))
            } else if typ == oracledb::DB_TYPE_INTERVAL_YM {
                row.get::<Option<oracledb::OracleIntervalYM>>(idx)
                    .map(|v| v.map(|x| Value::Text(x.to_string())))
            } else {
                row.get::<Option<String>>(idx)
                    .map(|value| value.map(Value::Text))
            };
            result
                .map(|value| value.unwrap_or(Value::Null))
                .map_err(query_error)
        })
        .collect::<EngineResult<Vec<_>>>()?;
    Ok(Row { values })
}

fn read_query(
    connection: &Connection,
    sql: &str,
    binds: &[&dyn ToDbValue],
    row_limit: usize,
) -> EngineResult<QueryResult> {
    let start = Instant::now();
    let cursor = connection.query(sql, binds).map_err(query_error)?;
    let columns = cursor
        .columns()
        .iter()
        .map(|meta| ColumnInfo {
            name: meta.name().into(),
            data_type: meta.db_type().to_string().into(),
            nullable: meta.nullable(),
            masked: false,
        })
        .collect();
    let mut rows = Vec::new();
    let mut bytes = 0;
    for row in cursor {
        if rows.len() == row_limit {
            return Err(EngineError::result_too_large(
                (row_limit + 1) as u64,
                row_limit as u64,
            ));
        }
        let row = decode_row(row.map_err(query_error)?)?;
        bytes += row
            .values
            .iter()
            .map(|v| match v {
                Value::Text(s) => s.len(),
                Value::Bytes(b) => b.len(),
                _ => 16,
            })
            .sum::<usize>();
        if bytes > RESULT_BYTE_LIMIT {
            return Err(EngineError::not_supported(
                "Oracle result exceeded 32 MiB. Select fewer columns or rows.",
            ));
        }
        rows.push(row);
    }
    Ok(QueryResult {
        columns,
        rows,
        affected_rows: None,
        execution_time_ms: start.elapsed().as_secs_f64() * 1000.,
    })
}

fn set_read_only_sql(query: &str) -> EngineResult<&str> {
    let sql = query.trim().trim_end_matches(';').trim_end();
    let refuse = || {
        EngineError::not_supported(
            "Oracle SQL editor accepts one read-only SELECT statement at a time",
        )
    };
    let statements = Parser::parse_sql(&GenericDialect {}, sql).map_err(|_| refuse())?;
    match statements.as_slice() {
        [Statement::Query(query)] if query.locks.is_empty() && !query_is_mutation(query) => {}
        _ => return Err(refuse()),
    }
    Ok(sql)
}

fn load_columns(
    connection: &Connection,
    schema: &str,
    table: &str,
) -> EngineResult<Vec<TableColumn>> {
    connection
        .query(COLUMN_LOOKUP, &[&schema, &table])
        .map_err(query_error)?
        .map(|row| {
            let row = row.map_err(query_error)?;
            Ok(TableColumn {
                name: row.get(0).map_err(query_error)?,
                data_type: row.get(1).map_err(query_error)?,
                nullable: row.get::<String>(2).map_err(query_error)? == "Y",
                default_value: None,
                is_primary_key: false,
                is_auto_increment: false,
            })
        })
        .collect()
}

fn primary_key(
    conn: &Connection,
    owner: &str,
    table: &str,
    require_editable_table: bool,
) -> EngineResult<Vec<String>> {
    let mut sql = String::from(
        "SELECT C.COLUMN_NAME FROM ALL_CONSTRAINTS A
         JOIN ALL_CONS_COLUMNS C ON C.OWNER = A.OWNER AND C.CONSTRAINT_NAME = A.CONSTRAINT_NAME
         WHERE A.OWNER = :1 AND A.TABLE_NAME = :2 AND A.CONSTRAINT_TYPE = 'P'",
    );
    if require_editable_table {
        // Views can declare unenforced keys; materialized views have backing tables.
        sql.push_str(
            " AND A.STATUS = 'ENABLED' AND A.VALIDATED = 'VALIDATED'
              AND EXISTS (SELECT 1 FROM ALL_TABLES T
                          WHERE T.OWNER = A.OWNER AND T.TABLE_NAME = A.TABLE_NAME)
              AND NOT EXISTS (SELECT 1 FROM ALL_MVIEWS M
                              WHERE M.OWNER = A.OWNER AND M.MVIEW_NAME = A.TABLE_NAME)",
        );
    }
    sql.push_str(" ORDER BY C.POSITION");
    conn.query(&sql, &[&owner, &table])
        .map_err(query_error)?
        .map(|r| {
            r.map_err(query_error)?
                .get::<String>(0)
                .map_err(query_error)
        })
        .collect()
}

fn edit_number(text: &str) -> EngineResult<OracleNumber> {
    let text = text.trim();
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let whole_digits = unsigned.find('.').unwrap_or(unsigned.len());
    let invalid = || {
        EngineError::validation(
            "Enter an Oracle NUMBER with at most 38 significant digits, without scientific notation",
        )
    };
    // The Thin driver expects a representable base-100 exponent. Bound it
    // before parsing so unexpectedly long user input cannot panic its encoder.
    if unsigned.len() > 180 || unsigned.bytes().filter(|&b| b == b'.').count() > 1 {
        return Err(invalid());
    }
    let digits: String = unsigned.chars().filter(|&c| c != '.').collect();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let initial_zeros = digits.bytes().take_while(|&b| b == b'0').count();
    let significant = digits.trim_matches('0').len();
    let exponent = whole_digits as isize - initial_zeros as isize - 1;
    if significant > 38 || (significant > 0 && !(-130..=125).contains(&exponent)) {
        return Err(invalid());
    }
    text.parse::<OracleNumber>().map_err(|_| invalid())
}

fn edit_bind(data_type: &str, value: &Value, nullable: bool) -> EngineResult<Bind> {
    let invalid = || EngineError::validation("Value does not match the Oracle column type");
    match (data_type, value) {
        ("NUMBER" | "FLOAT", Value::Int(n)) => Ok(Box::new(*n)),
        ("NUMBER" | "FLOAT", Value::Text(text)) => Ok(Box::new(edit_number(text)?)),
        ("NUMBER" | "FLOAT", Value::Null) if nullable => Ok(Box::new(oracledb::DB_TYPE_NUMBER)),
        ("CHAR" | "VARCHAR2", Value::Text(text)) if nullable || !text.is_empty() => {
            Ok(Box::new(text.clone()))
        }
        ("CHAR" | "VARCHAR2", Value::Null) if nullable => Ok(Box::new(oracledb::DB_TYPE_VARCHAR)),
        ("CHAR" | "VARCHAR2" | "NUMBER" | "FLOAT", _) => Err(invalid()),
        _ => Err(EngineError::not_supported(
            "Oracle grid edit supports CHAR, VARCHAR2, NUMBER and FLOAT only",
        )),
    }
}

fn build_cell_update(
    owner: &str,
    table: &str,
    keys: &[String],
    columns: &[TableColumn],
    locator: &RowData,
    data: &RowData,
) -> EngineResult<(String, Vec<Bind>)> {
    if keys.is_empty() || locator.columns.len() != keys.len() {
        return Err(EngineError::validation(
            "Oracle grid edit requires the complete table primary key",
        ));
    }
    if data.columns.len() != 1 {
        return Err(EngineError::validation(
            "Oracle grid edit updates one cell at a time",
        ));
    }
    let (field, value) =
        data.columns.iter().next().ok_or_else(|| {
            EngineError::validation("Oracle grid edit updates one cell at a time")
        })?;
    if keys.contains(field) {
        return Err(EngineError::not_supported(
            "Oracle grid edit cannot change primary keys",
        ));
    }
    let get_column = |name: &str| {
        columns
            .iter()
            .find(|column| column.name == name)
            .ok_or_else(|| EngineError::validation("Oracle column not found or not writable"))
    };
    let column = get_column(field)?;
    let mut binds = vec![edit_bind(&column.data_type, value, column.nullable)?];
    let mut predicates = Vec::with_capacity(keys.len());
    for key in keys {
        let value = locator.columns.get(key).ok_or_else(|| {
            EngineError::validation("Oracle grid edit requires the complete table primary key")
        })?;
        let slot = bind_slot(
            &mut binds,
            edit_bind(&get_column(key)?.data_type, value, false)?,
        );
        predicates.push(format!("{} = {slot}", identifier(key)?));
    }
    Ok((
        format!(
            "UPDATE {}.{} SET {} = :1 WHERE {}",
            identifier(owner)?,
            identifier(table)?,
            identifier(field)?,
            predicates.join(" AND "),
        ),
        binds,
    ))
}

fn update_one_row(
    execute: impl FnOnce() -> EngineResult<u64>,
    commit: impl FnOnce() -> EngineResult<()>,
    rollback: impl FnOnce() -> EngineResult<()>,
    usable: &Cell<bool>,
) -> EngineResult<u64> {
    match execute() {
        Ok(1) => match commit() {
            Ok(()) => Ok(1),
            Err(_) => {
                // Lost commit response can mean success on the server; never invite a retry.
                usable.set(false);
                let _ = rollback();
                Err(reconnect_required())
            }
        },
        result => {
            if rollback().is_err() {
                usable.set(false);
                return Err(reconnect_required());
            }
            match result {
                Ok(_) => Err(EngineError::validation(
                    "Oracle update did not match exactly one row. The change was rolled back.",
                )),
                Err(error) => Err(error),
            }
        }
    }
}

fn bind_value(value: &Value) -> EngineResult<Bind> {
    match value {
        Value::Text(text) => Ok(Box::new(text.clone())),
        Value::Int(n) => Ok(Box::new(*n)),
        Value::Float(n) if n.is_finite() => {
            let number = n
                .to_string()
                .parse::<OracleNumber>()
                .map_err(|_| EngineError::validation("Number is outside Oracle NUMBER range"))?;
            Ok(Box::new(number))
        }
        Value::Bool(value) => Ok(Box::new(*value)),
        _ => Err(EngineError::validation(
            "Oracle filters require text, a number, a boolean, or IS NULL",
        )),
    }
}

fn bind_slot(values: &mut Vec<Bind>, value: Bind) -> String {
    values.push(value);
    format!(":{}", values.len())
}

fn where_clause(
    options: &TableQueryOptions,
    columns: &[TableColumn],
) -> EngineResult<(String, Vec<Bind>)> {
    let mut binds = Vec::new();
    let mut predicates = Vec::new();
    for filter in options.filters.iter().flatten() {
        let column = identifier(&filter.column)?;
        let simple = match filter.operator {
            FilterOperator::Eq if matches!(filter.value, Value::Null) => {
                predicates.push(format!("{column} IS NULL"));
                continue;
            }
            FilterOperator::Neq if matches!(filter.value, Value::Null) => {
                predicates.push(format!("{column} IS NOT NULL"));
                continue;
            }
            FilterOperator::IsNull => {
                predicates.push(format!("{column} IS NULL"));
                continue;
            }
            FilterOperator::IsNotNull => {
                predicates.push(format!("{column} IS NOT NULL"));
                continue;
            }
            FilterOperator::Eq => "=",
            FilterOperator::Neq => "<>",
            FilterOperator::Gt => ">",
            FilterOperator::Gte => ">=",
            FilterOperator::Lt => "<",
            FilterOperator::Lte => "<=",
            FilterOperator::Like => {
                let pattern = filter
                    .value
                    .as_text()
                    .ok_or_else(|| EngineError::validation("Oracle LIKE needs a text pattern"))?;
                let slot = bind_slot(&mut binds, Box::new(pattern.to_owned()));
                predicates.push(format!("LOWER({column}) LIKE LOWER({slot})"));
                continue;
            }
            FilterOperator::Regex | FilterOperator::Text => {
                return Err(EngineError::not_supported(
                    "Oracle grid regex/full-text operators are not available",
                ));
            }
        };
        let slot = bind_slot(&mut binds, bind_value(&filter.value)?);
        predicates.push(format!("{column} {simple} {slot}"));
    }
    if let Some(term) = options.effective_search() {
        let bound = escape_like(term);
        let pattern = match options.search_mode {
            Some(SearchMode::StartsWith) => format!("{bound}%"),
            _ => format!("%{bound}%"),
        };
        let mut terms = Vec::new();
        for column in columns {
            if options
                .search_columns
                .as_ref()
                .is_some_and(|scope| !scope.contains(&column.name))
            {
                continue;
            }
            // Do not cast LONG, LOB, XML, object or binary columns to SQL text.
            if ![
                "VARCHAR2",
                "VARCHAR",
                "NVARCHAR2",
                "CHAR",
                "NCHAR",
                "NUMBER",
                "FLOAT",
                "BINARY_FLOAT",
                "BINARY_DOUBLE",
                "DATE",
            ]
            .contains(&column.data_type.as_str())
                && !column.data_type.starts_with("TIMESTAMP")
            {
                continue;
            }
            let name = identifier(&column.name)?;
            let slot = bind_slot(&mut binds, Box::new(pattern.clone()));
            terms.push(format!(
                "LOWER(CAST({name} AS VARCHAR2(4000))) LIKE LOWER({slot}) ESCAPE '\\'"
            ));
        }
        if terms.is_empty() {
            predicates.push("1 = 0".into());
        } else {
            predicates.push(format!("({})", terms.join(" OR ")));
        }
    }
    let sql = if predicates.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", predicates.join(" AND "))
    };
    Ok((sql, binds))
}

#[async_trait]
impl DataEngine for OracleDriver {
    fn driver_id(&self) -> &'static str {
        "oracle"
    }
    fn driver_name(&self) -> &'static str {
        "Oracle"
    }
    fn supports_ssh(&self) -> bool {
        false
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> EngineResult<()> {
        let config = config.clone();
        blocking(move || open_connection(config).map(drop)).await
    }

    async fn connect(&self, config: &ConnectionConfig) -> EngineResult<SessionId> {
        let config = config.clone();
        let session = blocking(move || open_connection(config)).await?;
        let id = SessionId::new();
        self.sessions
            .lock()
            .map_err(|_| lock_error())?
            .insert(id.clone(), Arc::new(Mutex::new(session)));
        Ok(id)
    }

    async fn ping(&self, id: SessionId) -> EngineResult<()> {
        self.with_session(id, |session| {
            session.connection.ping().map_err(connection_error)
        })
        .await
    }

    async fn disconnect(&self, id: SessionId) -> EngineResult<()> {
        let session = self.sessions.lock().map_err(|_| lock_error())?.remove(&id);
        blocking(move || match session {
            Some(session) => session
                .lock()
                .map_err(|_| lock_error())?
                .connection
                .close()
                .map_err(connection_error),
            None => Ok(()),
        })
        .await
    }

    async fn list_namespaces(&self, id: SessionId) -> EngineResult<Vec<Namespace>> {
        self.with_session(id, |session| {
            session.connection.query(
                "SELECT OWNER FROM ALL_OBJECTS WHERE OBJECT_TYPE IN ('TABLE','VIEW','MATERIALIZED VIEW')
                 UNION SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL ORDER BY 1",
                &[],
            ).map_err(query_error)?.map(|row| {
                let schema: String = row.map_err(query_error)?.get(0).map_err(query_error)?;
                Ok(Namespace::with_schema(&session.service, schema))
            }).collect()
        }).await
    }

    async fn list_collections(
        &self,
        id: SessionId,
        namespace: &Namespace,
        options: CollectionListOptions,
    ) -> EngineResult<CollectionList> {
        let namespace = namespace.clone();
        self.with_session(id, move |session| {
            let owner = owner(&namespace)?;
            let pattern = format!(
                "%{}%",
                escape_like(&options.search.unwrap_or_default().trim().to_lowercase())
            );
            let size = i64::from(options.page_size.unwrap_or(100).clamp(1, 1000));
            let offset = i64::from(options.page.unwrap_or(1).saturating_sub(1)) * size;
            let total_count = session
                .connection
                .query_row(&format!("SELECT COUNT(*) {OBJECTS}"), &[&owner, &pattern])
                .map_err(query_error)?
                .get(0)
                .map_err(query_error)?;
            let sql = format!(
                "SELECT OBJECT_NAME, OBJECT_TYPE {OBJECTS}
                ORDER BY OBJECT_NAME, OBJECT_TYPE OFFSET :3 ROWS FETCH NEXT :4 ROWS ONLY"
            );
            let collections = session
                .connection
                .query(&sql, &[&owner, &pattern, &offset, &size])
                .map_err(query_error)?
                .map(|row| {
                    let row = row.map_err(query_error)?;
                    let kind: String = row.get(1).map_err(query_error)?;
                    Ok(Collection {
                        namespace: namespace.clone(),
                        name: row.get(0).map_err(query_error)?,
                        collection_type: match kind.as_str() {
                            "VIEW" => CollectionType::View,
                            "MATERIALIZED VIEW" => CollectionType::MaterializedView,
                            _ => CollectionType::Table,
                        },
                    })
                })
                .collect::<EngineResult<_>>()?;
            Ok(CollectionList {
                collections,
                total_count,
            })
        })
        .await
    }

    async fn describe_table(
        &self,
        id: SessionId,
        namespace: &Namespace,
        table: &str,
    ) -> EngineResult<TableSchema> {
        let owner = owner(namespace)?.to_owned();
        let table = table.to_owned();
        self.with_session(id, move |session| {
            let conn = &session.connection;
            let mut columns = load_columns(conn, &owner, &table)?;
            if columns.is_empty() {
                return Err(EngineError::validation(
                    "Oracle table/view not found or not accessible",
                ));
            }
            let keys = primary_key(conn, &owner, &table, true)?;
            for column in &mut columns {
                column.is_primary_key = keys.contains(&column.name);
            }
            Ok(TableSchema {
                columns,
                primary_key: (!keys.is_empty()).then_some(keys),
                foreign_keys: Vec::new(),
                row_count_estimate: None,
                indexes: Vec::new(),
            })
        })
        .await
    }

    async fn create_database(
        &self,
        _id: SessionId,
        _name: &str,
        _options: Option<Value>,
    ) -> EngineResult<()> {
        Err(EngineError::not_supported(
            "Oracle database creation and deletion are not supported",
        ))
    }

    async fn drop_database(&self, _id: SessionId, _name: &str) -> EngineResult<()> {
        Err(EngineError::not_supported(
            "Oracle database creation and deletion are not supported",
        ))
    }

    async fn execute(
        &self,
        id: SessionId,
        query: &str,
        _query_id: QueryId,
    ) -> EngineResult<QueryResult> {
        let query = set_read_only_sql(query)?.to_owned();
        self.with_session(id, move |session| {
            let conn = &session.connection;
            conn.execute("SET TRANSACTION READ ONLY", &[])
                .map_err(query_error)?;
            let result = read_query(conn, &query, &[], QUERY_ROW_LIMIT);
            if conn.rollback().is_err() {
                session.usable.set(false);
                return Err(reconnect_required());
            }
            result
        })
        .await
    }

    fn supports_mutations(&self) -> bool {
        true
    }

    async fn update_row(
        &self,
        id: SessionId,
        namespace: &Namespace,
        table: &str,
        locator: &RowData,
        data: &RowData,
    ) -> EngineResult<QueryResult> {
        let owner = owner(namespace)?.to_owned();
        let table = table.to_owned();
        let locator = locator.clone();
        let data = data.clone();
        self.with_session(id, move |session| {
            let conn = &session.connection;
            let keys = primary_key(conn, &owner, &table, true)?;
            let columns = load_columns(conn, &owner, &table)?;
            let (sql, binds) = build_cell_update(&owner, &table, &keys, &columns, &locator, &data)?;
            let field = data.columns.keys().next().ok_or_else(|| {
                EngineError::validation("Oracle grid edit updates one cell at a time")
            })?;
            let writable: u64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM ALL_TAB_COLS WHERE OWNER = :1 AND TABLE_NAME = :2
                    AND COLUMN_NAME = :3 AND HIDDEN_COLUMN = 'NO' AND VIRTUAL_COLUMN = 'NO'
                    AND IDENTITY_COLUMN = 'NO'",
                    &[&owner, &table, field],
                )
                .map_err(query_error)?
                .get(0)
                .map_err(query_error)?;
            if writable != 1 {
                return Err(EngineError::not_supported(
                    "Generated or hidden Oracle columns cannot be edited",
                ));
            }
            let params: Vec<&dyn ToDbValue> = binds.iter().map(|bind| bind.as_ref()).collect();
            let start = Instant::now();
            let affected_rows = update_one_row(
                || {
                    conn.execute(&sql, &params)
                        .map(|result| result.rows_affected())
                        .map_err(query_error)
                },
                || conn.commit().map_err(query_error),
                || conn.rollback().map_err(query_error),
                &session.usable,
            )?;
            Ok(QueryResult {
                affected_rows: Some(affected_rows),
                execution_time_ms: start.elapsed().as_secs_f64() * 1000.,
                ..QueryResult::empty()
            })
        })
        .await
    }

    async fn preview_table(
        &self,
        id: SessionId,
        namespace: &Namespace,
        table: &str,
        limit: u32,
    ) -> EngineResult<QueryResult> {
        self.query_table(
            id,
            namespace,
            table,
            TableQueryOptions {
                page: Some(1),
                page_size: Some(limit),
                count_mode: Some(qore_core::types::CountMode::None),
                ..Default::default()
            },
        )
        .await
        .map(|page| page.result)
    }

    async fn query_table(
        &self,
        id: SessionId,
        namespace: &Namespace,
        table: &str,
        options: TableQueryOptions,
    ) -> EngineResult<PaginatedQueryResult> {
        let owner = owner(namespace)?.to_owned();
        let table = table.to_owned();
        self.with_session(id, move |session| {
            let conn = &session.connection;
            let qualified = format!("{}.{}", identifier(&owner)?, identifier(&table)?);
            let columns = if options.effective_search().is_some() {
                load_columns(conn, &owner, &table)?
            } else {
                Vec::new()
            };
            let (filter, mut binds) = where_clause(&options, &columns)?;
            let total = if options.wants_exact_total() {
                let params: Vec<&dyn ToDbValue> = binds.iter().map(|bind| bind.as_ref()).collect();
                Some(
                    conn.query_row(
                        &format!("SELECT COUNT(*) FROM {qualified}{filter}"),
                        &params,
                    )
                    .map_err(query_error)?
                    .get(0)
                    .map_err(query_error)?,
                )
            } else {
                None
            };
            let mut sql = format!("SELECT * FROM {qualified}{filter}");
            let key = primary_key(conn, &owner, &table, false)?;
            let mut order = Vec::new();
            if let Some(name) = options.sort_column.as_deref() {
                let direction = if options.sort_direction == Some(SortDirection::Desc) {
                    "DESC"
                } else {
                    "ASC"
                };
                order.push(format!("{} {direction} NULLS LAST", identifier(name)?));
            }
            for column in &key {
                if options.sort_column.as_deref() != Some(column) {
                    order.push(format!("{} ASC", identifier(column)?));
                }
            }
            if !order.is_empty() {
                sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
            }
            let size = options.effective_page_size();
            let offset = bind_slot(&mut binds, Box::new(options.offset() as i64));
            let take = bind_slot(&mut binds, Box::new(i64::from(size) + 1));
            sql.push_str(&format!(
                " OFFSET {offset} ROWS FETCH NEXT {take} ROWS ONLY"
            ));
            let params: Vec<&dyn ToDbValue> = binds.iter().map(|bind| bind.as_ref()).collect();
            let result = read_query(conn, &sql, &params, size as usize + 1)?;
            let mut page = PaginatedQueryResult::from_optional_total(
                result,
                total,
                options.effective_page().max(1),
                size,
            );
            if !key.is_empty() {
                page.ordering_guarantee = OrderingGuarantee::Stable;
            }
            Ok(page)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qore_core::types::{ColumnFilter, CountMode};

    fn fixture() -> ConnectionConfig {
        ConnectionConfig {
            driver: "oracle".into(),
            host: "localhost".into(),
            port: 1521,
            username: "fixture_reader".into(),
            password: "placeholder-only".into(),
            database: Some("FREEPDB1".into()),
            ..Default::default()
        }
    }

    #[test]
    fn constructs_easy_connect_without_credentials_and_never_falls_back_from_tls() {
        let mut config = fixture();
        assert_eq!(
            descriptor(&config).unwrap(),
            "tcp://localhost:1521/FREEPDB1"
        );
        config.host = "::1".into();
        config.ssl = true;
        assert_eq!(descriptor(&config).unwrap(), "tcps://[::1]:1521/FREEPDB1");
        config.ssl_mode = Some("prefer".into());
        assert!(descriptor(&config).is_err());
        config.ssl_mode = None;
        config.database = Some("(SID=DEMO)".into());
        assert!(descriptor(&config).is_err());
        config.database = Some("FREEPDB1".into());
        config.host = "host/anotherService".into();
        assert!(descriptor(&config).is_err());
        config.host = "localhost".into();
        config.database = None;
        assert!(descriptor(&config).is_err());
    }

    #[test]
    fn query_editor_requires_a_single_read_only_select() {
        assert_eq!(
            set_read_only_sql("WITH c AS (SELECT 1 n FROM dual) SELECT n FROM c;").unwrap(),
            "WITH c AS (SELECT 1 n FROM dual) SELECT n FROM c"
        );
        for sql in [
            "UPDATE data SET id = 2",
            "BEGIN NULL; END;",
            "SELECT * FROM data FOR UPDATE",
            "SELECT 1 FROM dual; SELECT 2 FROM dual",
            "SELECT secret INTO new_table FROM data",
            "CREATE TABLE a (id NUMBER)",
            "/* no executable SQL */",
        ] {
            assert!(
                set_read_only_sql(sql).is_err(),
                "unexpectedly accepted: {sql}"
            );
        }
    }

    #[test]
    fn structured_predicates_use_bound_data_and_separate_search_scope() {
        let make_filter = |column: &str, operator, value| ColumnFilter {
            column: column.into(),
            operator,
            value,
            options: Default::default(),
        };
        let make_column = |name: &str, data_type: &str| TableColumn {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            default_value: None,
            is_primary_key: false,
            is_auto_increment: false,
        };
        let mut options = TableQueryOptions {
            filters: Some(vec![
                make_filter("STATUS", FilterOperator::Eq, Value::Text("O'Hara".into())),
                make_filter("BALANCE", FilterOperator::Gte, Value::Float(1.25)),
                make_filter("NOTE", FilterOperator::IsNull, Value::Null),
            ]),
            search: Some("50%_".into()),
            search_mode: Some(SearchMode::StartsWith),
            search_columns: Some(vec!["NAME".into(), "DATA".into()]),
            ..Default::default()
        };
        let columns = [
            make_column("NAME", "VARCHAR2"),
            make_column("DATA", "BLOB"),
            make_column("HIDDEN", "VARCHAR2"),
        ];
        let (sql, values) = where_clause(&options, &columns).unwrap();
        assert_eq!(
            sql,
            r#" WHERE "STATUS" = :1 AND "BALANCE" >= :2 AND "NOTE" IS NULL AND (LOWER(CAST("NAME" AS VARCHAR2(4000))) LIKE LOWER(:3) ESCAPE '\')"#
        );
        assert_eq!(values.len(), 3);
        assert_eq!(values[0].db_type(), oracledb::DB_TYPE_VARCHAR);
        assert_eq!(values[1].db_type(), oracledb::DB_TYPE_NUMBER);
        assert_eq!(escape_like(r"50%_\"), r"50\%\_\\");
        options.filters = Some(vec![make_filter(
            "NAME\"",
            FilterOperator::Eq,
            Value::Int(1),
        )]);
        assert!(where_clause(&options, &columns).is_err());
    }

    fn update_column(name: &str, data_type: &str) -> TableColumn {
        TableColumn {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            default_value: None,
            is_primary_key: false,
            is_auto_increment: false,
        }
    }

    #[test]
    fn oracle_grid_update_requires_complete_key_and_binds_untrusted_values() {
        let columns = [
            update_column("ID", "NUMBER"),
            update_column("Tenant", "VARCHAR2"),
            update_column("Value", "VARCHAR2"),
            update_column("LAST_CHANGE", "TIMESTAMP(6)"),
        ];
        let keys = ["Tenant".to_owned(), "ID".to_owned()];
        let pk = RowData::new()
            .with_column("ID", Value::Int(1))
            .with_column("Tenant", Value::Text("b' --".into()));
        let data = RowData::new().with_column("Value", Value::Text("a' --".into()));
        let update = |table: &str, keys: &[String], pk: &RowData, data: &RowData| {
            build_cell_update("My Schema", table, keys, &columns, pk, data)
        };
        let (sql, binds) = update("TABLE", &keys, &pk, &data).unwrap();
        assert_eq!(
            sql,
            r#"UPDATE "My Schema"."TABLE" SET "Value" = :1 WHERE "Tenant" = :2 AND "ID" = :3"#
        );
        assert_eq!(binds.len(), 3);
        assert_eq!(binds[0].db_type(), oracledb::DB_TYPE_VARCHAR);
        assert_eq!(binds[1].db_type(), oracledb::DB_TYPE_VARCHAR);
        assert_eq!(binds[2].db_type(), oracledb::DB_TYPE_NUMBER);
        assert!(update("TABLE", &[], &pk, &data).is_err());
        assert!(update("TA\"BLE", &keys, &pk, &data).is_err());
        assert!(
            update(
                "TABLE",
                &keys,
                &RowData::new().with_column("ID", Value::Int(1)),
                &data
            )
            .is_err()
        );
        let null_pk = RowData::new()
            .with_column("ID", Value::Int(1))
            .with_column("Tenant", Value::Null);
        assert!(update("TABLE", &keys, &null_pk, &data).is_err());
        for invalid in [
            RowData::new(),
            RowData::new().with_column("ID", Value::Int(2)),
            RowData::new().with_column("LAST_CHANGE", Value::Text("2026-12-09".into())),
            data.clone()
                .with_column("LAST_CHANGE", Value::Text("2026-12-09".into())),
        ] {
            assert!(update("TABLE", &keys, &pk, &invalid).is_err());
        }
        assert!(OracleDriver::default().capabilities().mutations);
        assert!(!OracleDriver::default().capabilities().transactions);
    }

    #[test]
    fn oracle_grid_number_preserves_decimal_precision_and_validates_wire_range() {
        let exact = "123456789012345678901234567890.12345678";
        assert_eq!(edit_number(exact).unwrap().to_string(), exact);
        assert_eq!(edit_number("-0.000001").unwrap().to_string(), "-0.000001");
        for invalid in ["", ".", "12.3.4", "1e2", "1,23", "１２", "0 OR 1=1"] {
            assert!(edit_number(invalid).is_err(), "{invalid}");
        }
        assert!(edit_number(&"9".repeat(39)).is_err());
        assert!(edit_number(&format!("1{}", "0".repeat(126))).is_err());
        assert!(edit_number(&format!("0.{}1", "0".repeat(130))).is_err());
        assert!(edit_number(&format!("0.{}1", "0".repeat(129))).is_ok());
    }

    #[test]
    fn oracle_grid_mutation_never_commits_more_or_less_than_one_row() {
        let usable = Cell::new(true);
        let commits = Cell::new(0);
        let rollbacks = Cell::new(0);
        let commit = || {
            commits.set(commits.get() + 1);
            Ok(())
        };
        let rollback = || {
            rollbacks.set(rollbacks.get() + 1);
            Ok(())
        };
        for count in [0, 2] {
            assert!(update_one_row(|| Ok(count), commit, rollback, &usable).is_err());
        }
        assert!(
            update_one_row(
                || Err(EngineError::execution_error("server rejected update")),
                commit,
                rollback,
                &usable
            )
            .is_err()
        );
        assert_eq!(commits.get(), 0);
        assert_eq!(rollbacks.get(), 3);
        assert_eq!(
            update_one_row(|| Ok(1), commit, rollback, &usable).unwrap(),
            1
        );
        assert_eq!(commits.get(), 1);
        assert_eq!(rollbacks.get(), 3);
        assert!(usable.get());
        assert!(
            update_one_row(
                || Ok(1),
                || Err(EngineError::execution_error("lost commit response")),
                rollback,
                &usable
            )
            .is_err()
        );
        assert!(!usable.get());
        assert_eq!(rollbacks.get(), 4);
        usable.set(true);
        assert!(
            update_one_row(
                || Ok(2),
                commit,
                || Err(EngineError::execution_error("lost rollback response")),
                &usable
            )
            .is_err()
        );
        assert!(!usable.get());
        assert_eq!(commits.get(), 1);
    }

    fn live_fixture() -> (ConnectionConfig, String) {
        let mut config = fixture();
        config.host =
            std::env::var("DBAVER_ORACLE_HOST").expect("DBAVER_ORACLE_HOST not configured");
        config.port = std::env::var("DBAVER_ORACLE_PORT")
            .unwrap_or_else(|_| "1521".into())
            .parse()
            .unwrap();
        config.username =
            std::env::var("DBAVER_ORACLE_USERNAME").expect("DBAVER_ORACLE_USERNAME not configured");
        config.password =
            std::env::var("DBAVER_ORACLE_PASSWORD").expect("DBAVER_ORACLE_PASSWORD not configured");
        config.database =
            Some(std::env::var("DBAVER_ORACLE_SERVICE").unwrap_or_else(|_| "FREEPDB1".into()));
        let schema =
            std::env::var("DBAVER_ORACLE_SCHEMA").expect("DBAVER_ORACLE_SCHEMA not configured");
        (config, schema)
    }

    #[tokio::test]
    #[ignore = "requires an explicitly configured disposable Oracle Free database and DBAVER_EDIT_FIXTURE table"]
    async fn oracle_free_live_grid_edit() {
        let (config, owner) = live_fixture();
        let ns = Namespace::with_schema(config.database.as_deref().unwrap(), owner);
        let driver = OracleDriver::default();
        let writer = driver.connect(&config).await.unwrap();
        let table = "DBAVER_EDIT_FIXTURE";
        assert_eq!(
            driver
                .describe_table(writer, &ns, table)
                .await
                .unwrap()
                .primary_key
                .unwrap(),
            ["TENANT_ID", "ID"]
        );
        let key = |tenant| {
            RowData::new()
                .with_column("TENANT_ID", Value::Int(tenant))
                .with_column("ID", Value::Int(1))
        };
        let new_label = RowData::new().with_column("LABEL", Value::Text("Nhật ký O'Brien".into()));
        let amount = RowData::new().with_column(
            "AMOUNT",
            Value::Text("1234567890123456789012345678.12345".into()),
        );
        let original = RowData::new().with_column("LABEL", Value::Text("original".into()));
        assert!(
            driver
                .update_row(writer, &ns, table, &key(3), &new_label)
                .await
                .is_err()
        );
        assert!(
            driver
                .update_row(
                    writer,
                    &ns,
                    table,
                    &RowData::new().with_column("ID", Value::Int(1)),
                    &new_label
                )
                .await
                .is_err()
        );
        assert!(
            driver
                .insert_row(writer, &ns, table, &new_label)
                .await
                .is_err()
        );
        assert!(
            driver
                .delete_row(writer, &ns, table, &key(1))
                .await
                .is_err()
        );
        assert_eq!(
            driver
                .update_row(writer, &ns, table, &key(1), &new_label)
                .await
                .unwrap()
                .affected_rows,
            Some(1)
        );
        assert_eq!(
            driver
                .update_row(writer, &ns, table, &key(1), &amount)
                .await
                .unwrap()
                .affected_rows,
            Some(1)
        );
        let reader = driver.connect(&config).await.unwrap();
        let page = driver.preview_table(reader, &ns, table, 10).await.unwrap();
        assert_eq!(page.rows.len(), 2);
        assert_eq!(
            page.rows[0].values[2].as_text(),
            new_label.columns["LABEL"].as_text()
        );
        assert_eq!(
            page.rows[0].values[3].as_text(),
            amount.columns["AMOUNT"].as_text()
        );
        assert_eq!(page.rows[1].values[2].as_text(), Some("other"));
        assert!(matches!(page.rows[1].values[3], Value::Int(0)));
        driver
            .update_row(writer, &ns, table, &key(1), &original)
            .await
            .unwrap();
        driver
            .update_row(
                writer,
                &ns,
                table,
                &key(1),
                &RowData::new().with_column("AMOUNT", Value::Int(0)),
            )
            .await
            .unwrap();
        driver.disconnect(reader).await.unwrap();
        driver.disconnect(writer).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires an explicitly configured disposable Oracle Free database and DBAVER_FIXTURE view"]
    async fn oracle_free_live_read_only_flow() {
        let (config, schema) = live_fixture();
        let driver = OracleDriver::default();
        driver.test_connection(&config).await.unwrap();
        let id = driver.connect(&config).await.unwrap();
        let namespaces = driver.list_namespaces(id.clone()).await.unwrap();
        let ns = namespaces
            .into_iter()
            .find(|n| n.schema.as_deref() == Some(&schema))
            .unwrap();
        let objects = driver
            .list_collections(
                id.clone(),
                &ns,
                CollectionListOptions {
                    search: Some("DBAVER_FIXTURE".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            objects
                .collections
                .iter()
                .any(|item| item.name == "DBAVER_FIXTURE")
        );
        let table = driver
            .describe_table(id.clone(), &ns, "DBAVER_FIXTURE")
            .await
            .unwrap();
        assert!(table.columns.iter().any(|c| c.name == "ID"));
        let page = driver
            .query_table(
                id.clone(),
                &ns,
                "DBAVER_FIXTURE",
                TableQueryOptions {
                    count_mode: Some(CountMode::Exact),
                    page: Some(1),
                    page_size: Some(1),
                    filters: Some(vec![ColumnFilter {
                        column: "ID".into(),
                        operator: FilterOperator::Gt,
                        value: Value::Int(1),
                        options: Default::default(),
                    }]),
                    search: Some("demo".into()),
                    sort_column: Some("ID".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page.total_rows, Some(2));
        assert!(page.has_more);
        assert!(matches!(page.result.rows[0].values[0], Value::Int(2)));
        assert!(
            driver
                .execute(id.clone(), "SELECT 1 FROM DUAL", QueryId::new())
                .await
                .is_ok()
        );
        assert!(
            driver
                .execute(id.clone(), "DELETE FROM DBAVER_FIXTURE", QueryId::new())
                .await
                .is_err()
        );
        driver.disconnect(id).await.unwrap();
    }
}
