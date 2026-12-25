-- 사용 설명서 영상용 샘플 데이터 (Oracle 23ai, 접속한 계정의 스키마에 만든다)
-- 문장은 "/" 만 있는 줄로 나눈다. 이미 있는 테이블과 데이터는 그대로 두므로 여러 번 실행해도 된다.
-- 두 언어판이 영상을 함께 쓰므로 값은 영어로 적는다. 값은 모두 행 번호로 계산해 다시 만들어도 같다.
CREATE TABLE IF NOT EXISTS customers (
  id         NUMBER(10)    CONSTRAINT pk_customers PRIMARY KEY,
  name       VARCHAR2(60)  NOT NULL,
  email      VARCHAR2(120) NOT NULL,
  city       VARCHAR2(40),
  grade      VARCHAR2(10)  NOT NULL,
  joined_at  DATE          NOT NULL
)
/
CREATE TABLE IF NOT EXISTS products (
  id         NUMBER(10)    CONSTRAINT pk_products PRIMARY KEY,
  name       VARCHAR2(80)  NOT NULL,
  category   VARCHAR2(30)  NOT NULL,
  price      NUMBER(10)    NOT NULL,
  stock      NUMBER(10)    NOT NULL,
  spec       VARCHAR2(400) CONSTRAINT ck_products_spec CHECK (spec IS JSON)
)
/
CREATE TABLE IF NOT EXISTS orders (
  id          NUMBER(10)   CONSTRAINT pk_orders PRIMARY KEY,
  customer_id NUMBER(10)   NOT NULL CONSTRAINT fk_orders_customer REFERENCES customers (id),
  receiver    VARCHAR2(60) NOT NULL,
  status      VARCHAR2(12) NOT NULL,
  amount      NUMBER(12)   NOT NULL,
  ordered_at  DATE         NOT NULL
)
/
CREATE TABLE IF NOT EXISTS order_items (
  order_id    NUMBER(10)   NOT NULL CONSTRAINT fk_items_order REFERENCES orders (id),
  line_no     NUMBER(3)    NOT NULL,
  product_id  NUMBER(10)   NOT NULL CONSTRAINT fk_items_product REFERENCES products (id),
  quantity    NUMBER(5)    NOT NULL,
  unit_price  NUMBER(10)   NOT NULL,
  CONSTRAINT pk_order_items PRIMARY KEY (order_id, line_no)
)
/
CREATE INDEX IF NOT EXISTS ix_orders_customer ON orders (customer_id, ordered_at)
/
COMMENT ON TABLE customers IS 'Customers'
/
COMMENT ON TABLE products IS 'Products on sale'
/
COMMENT ON TABLE orders IS 'Orders'
/
COMMENT ON TABLE order_items IS 'Products in each order'
/
COMMENT ON COLUMN customers.grade IS 'BASIC, SILVER, GOLD'
/
COMMENT ON COLUMN orders.receiver IS 'Person who receives the order'
/
COMMENT ON COLUMN orders.status IS 'PENDING, PAID, SHIPPED, DELIVERED, CANCELLED'
/
COMMENT ON COLUMN orders.amount IS 'Total of the order items'
/
INSERT INTO customers (id, name, email, city, grade, joined_at)
SELECT n, given || ' ' || family, LOWER(given || '.' || family) || n || '@example.com',
       DECODE(MOD(n, 5), 0, 'Seoul', 1, 'Busan', 2, 'Incheon', 3, 'Daegu', 'Jeju'),
       DECODE(MOD(n, 6), 0, 'GOLD', 1, 'SILVER', 2, 'SILVER', 'BASIC'),
       DATE '2026-01-05' + n * 3
FROM (SELECT LEVEL n,
             DECODE(MOD(LEVEL, 8), 0, 'Minji', 1, 'Junho', 2, 'Sora', 3, 'Daniel', 4, 'Hana', 5, 'Woojin', 6, 'Emma', 'Lucas') given,
             DECODE(MOD(LEVEL, 7), 0, 'Kim', 1, 'Lee', 2, 'Park', 3, 'Choi', 4, 'Jung', 5, 'Han', 'Yoon') family
      FROM dual CONNECT BY LEVEL <= 50)
WHERE NOT EXISTS (SELECT 1 FROM customers)
/
INSERT INTO products (id, name, category, price, stock, spec)
SELECT n, DECODE(MOD(n, 4), 0, 'Compact ', 1, 'Classic ', 2, 'Pro ', 'Light ') || item, category,
       5000 + MOD(n * 37, 60) * 1000, MOD(n * 53, 200),
       '{"color":"' || DECODE(MOD(n, 3), 0, 'black', 1, 'white', 'gray') || '","weight_g":' || (150 + n * 25)
            || ',"tags":["' || LOWER(category) || '","new"],"size":{"w":' || (10 + n) || ',"h":' || (5 + MOD(n, 9)) || '}}'
FROM (SELECT LEVEL n,
             DECODE(MOD(LEVEL, 6), 0, 'Keyboard', 1, 'Mouse', 2, 'Desk Lamp', 3, 'Notebook', 4, 'Backpack', 'Mug') item,
             DECODE(MOD(LEVEL, 6), 0, 'DIGITAL', 1, 'DIGITAL', 2, 'HOME', 3, 'OFFICE', 4, 'FASHION', 'HOME') category
      FROM dual CONNECT BY LEVEL <= 24)
WHERE NOT EXISTS (SELECT 1 FROM products)
/
INSERT INTO orders (id, customer_id, receiver, status, amount, ordered_at)
SELECT o.n, c.id, c.name,
       DECODE(MOD(o.n, 7), 0, 'PENDING', 1, 'PAID', 2, 'SHIPPED', 3, 'DELIVERED', 4, 'PENDING', 5, 'PAID', 'CANCELLED'),
       0, DATE '2026-09-01' + TRUNC(o.n / 5)
FROM (SELECT LEVEL n FROM dual CONNECT BY LEVEL <= 500) o
JOIN customers c ON c.id = MOD(o.n * 17, 50) + 1
WHERE NOT EXISTS (SELECT 1 FROM orders)
/
INSERT INTO order_items (order_id, line_no, product_id, quantity, unit_price)
SELECT o.id, l.n, p.id, MOD(o.id + l.n, 3) + 1, p.price
FROM orders o
JOIN (SELECT LEVEL n FROM dual CONNECT BY LEVEL <= 3) l ON l.n <= MOD(o.id, 3) + 1
JOIN products p ON p.id = MOD(o.id * 5 + l.n * 7, 24) + 1
WHERE NOT EXISTS (SELECT 1 FROM order_items)
/
UPDATE orders o
SET amount = (SELECT SUM(i.quantity * i.unit_price) FROM order_items i WHERE i.order_id = o.id)
WHERE amount = 0
/
CREATE OR REPLACE VIEW v_customer_sales AS
SELECT c.id, c.name, c.grade, COUNT(o.id) AS order_count, SUM(o.amount) AS total_amount
FROM customers c
JOIN orders o ON o.customer_id = c.id
WHERE o.status <> 'CANCELLED'
GROUP BY c.id, c.name, c.grade
/
CREATE OR REPLACE FUNCTION fn_order_total (p_order_id IN NUMBER) RETURN NUMBER IS
  v_total NUMBER;
BEGIN
  -- Total price of the products in one order
  SELECT NVL(SUM(quantity * unit_price), 0) INTO v_total
  FROM order_items
  WHERE order_id = p_order_id;
  RETURN v_total;
END;
/
