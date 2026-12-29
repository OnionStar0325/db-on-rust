//! SQL Server MONEY / SMALLMONEY 는 저장한 자릿수 그대로 읽힌다.
//!
//! 게시된 tiberius 는 이 값을 실수로 바꿔 큰 금액의 끝자리를 잃는다. vendor/tiberius 의 패치가 빠지면 이 테스트가 실패한다.
//! 서버 없이 돌도록, TDS 응답(로그인, 결과 한 개)만 돌려주는 가짜 서버를 쓴다.

use db_core::{ColumnType, DataValue, DbDriver};
use db_drivers::MssqlDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// 요청 메시지 하나를 끝(EOM)까지 읽는다
async fn read_message(s: &mut TcpStream) {
    loop {
        let mut head = [0u8; 8];
        s.read_exact(&mut head).await.unwrap();
        let mut body = vec![0; u16::from_be_bytes([head[2], head[3]]) as usize - 8];
        s.read_exact(&mut body).await.unwrap();
        if head[1] & 1 == 1 {
            return;
        }
    }
}

async fn reply(s: &mut TcpStream, body: &[u8]) {
    let mut out = vec![0x04, 0x01];
    out.extend(((body.len() + 8) as u16).to_be_bytes());
    out.extend([0, 0, 1, 0]);
    out.extend(body);
    s.write_all(&out).await.unwrap();
}

const DONE: [u8; 13] = [0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// MONEY 의 전송 형식: 상위 4바이트, 하위 4바이트 (각각 리틀 엔디언)
fn money(v: i64) -> Vec<u8> {
    [((v >> 32) as i32).to_le_bytes(), (v as u32).to_le_bytes()].concat()
}

/// 컬럼 4개: MONEY NULL, SMALLMONEY NULL (길이가 붙는 형식), MONEY NOT NULL, SMALLMONEY NOT NULL (고정 길이)
fn result(rows: &[(Option<i64>, Option<i32>, i64, i32)]) -> Vec<u8> {
    let mut b = vec![0x81, 4, 0];
    for (ty, name) in [(&[0x6e, 8][..], 'a'), (&[0x6e, 4], 'b'), (&[0x3c], 'c'), (&[0x7a], 'd')] {
        b.extend([0, 0, 0, 0, 1, 0]);
        b.extend(ty);
        b.extend([1, name as u8, 0]);
    }
    for (a, small, c, d) in rows {
        // 앞의 두 값이 NULL 이면 NULL 비트맵을 쓰는 행(NBCROW)으로 보낸다
        if a.is_none() && small.is_none() {
            b.extend([0xd2, 0b0011]);
        } else {
            b.push(0xd1);
            match a {
                Some(v) => [vec![8], money(*v)].concat().iter().for_each(|x| b.push(*x)),
                None => b.push(0),
            }
            match small {
                Some(v) => [vec![4], v.to_le_bytes().to_vec()].concat().iter().for_each(|x| b.push(*x)),
                None => b.push(0),
            }
        }
        b.extend(money(*c));
        b.extend(d.to_le_bytes());
    }
    b.extend(DONE);
    b
}

#[tokio::test]
async fn money_keeps_every_digit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rows = [
        (Some(i64::MAX), Some(i32::MAX), i64::MIN, i32::MIN),
        (Some(i64::MAX - 1), Some(-1), 5_497_558_138_880_001, 1),
        (None, Some(0), 0, 10_000),
        (Some(-5), None, 4_294_967_296, -5),
        (None, None, -4_294_967_297, 15_000),
    ];
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        read_message(&mut s).await; // PRELOGIN: 버전, 암호화 안 함
        reply(&mut s, &[0, 0, 11, 0, 6, 1, 0, 17, 0, 1, 0xff, 16, 0, 0, 0, 0, 0, 2]).await;
        read_message(&mut s).await; // LOGIN7
        let mut ack = vec![0xad, 10, 0, 1, 0x74, 0, 0, 4, 0, 16, 0, 0, 0];
        ack.extend(DONE);
        reply(&mut s, &ack).await;
        for _ in 0..2 {
            read_message(&mut s).await;
            reply(&mut s, &result(&rows)).await;
        }
    });

    let mut conn = MssqlDriver.connect(&format!("mssql://u:p@127.0.0.1:{port}/d?encrypt=disable")).await.unwrap();
    let all = conn.execute_query("SELECT a, b, c, d FROM t", &[], CancellationToken::new()).await.unwrap();
    let mut cursor = conn.open_cursor("SELECT a, b, c, d FROM t", &[], CancellationToken::new()).await.unwrap();
    let (paged, _) = cursor.fetch(100).await.unwrap();
    server.await.unwrap();

    let text = |s: &str| DataValue::Text(s.into());
    let float = DataValue::Float;
    let want = [
        [text("922337203685477.5807"), float(214748.3647), text("-922337203685477.5808"), float(-214748.3648)],
        [text("922337203685477.5806"), float(-0.0001), text("549755813888.0001"), float(0.0001)],
        [DataValue::Null, float(0.0), float(0.0), float(1.0)],
        [float(-0.0005), DataValue::Null, float(429496.7296), float(-0.0005)],
        [DataValue::Null, DataValue::Null, float(-429496.7297), float(1.5)],
    ];
    for got in [&all.rows, &paged] {
        assert_eq!(got.iter().map(|r| r.values.clone()).collect::<Vec<_>>(), want);
    }
    assert!(all.columns.iter().all(|c| c.data_type == ColumnType::Float));
}
