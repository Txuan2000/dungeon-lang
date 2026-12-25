# std.math

Dùng bằng `import std.math`.

Hàm toán học trên `float` và vài hàm tổng quát (`min`, `max`, `clamp`, `gcd`).

## Hằng

### `PI`

```dg
const PI: float = 3.141592653589793
```

Số pi.

### `E`

```dg
const E: float = 2.718281828459045
```

Số e.

## Hàm

### `sin`

```dg
fn sin(x: float) -> float
```

Sin (radian).

### `cos`

```dg
fn cos(x: float) -> float
```

Cos (radian).

### `tan`

```dg
fn tan(x: float) -> float
```

Tan (radian).

### `atan2`

```dg
fn atan2(y: float, x: float) -> float
```

Góc (radian) của điểm `(x, y)`.

### `exp`

```dg
fn exp(x: float) -> float
```

`e` mũ `x`.

### `ln`

```dg
fn ln(x: float) -> float
```

Logarit tự nhiên.

### `log10`

```dg
fn log10(x: float) -> float
```

Logarit cơ số 10.

### `pow`

```dg
fn pow(x: float, y: float) -> float
```

`x` mũ `y`.

### `floor`

```dg
fn floor(x: float) -> float
```

Làm tròn xuống.

### `ceil`

```dg
fn ceil(x: float) -> float
```

Làm tròn lên.

### `round`

```dg
fn round(x: float) -> float
```

Làm tròn tới số nguyên gần nhất; nửa thì làm tròn xa 0.

### `min`

```dg
fn min[T: Ord](a: T, b: T) -> T
```

Nhỏ hơn trong hai giá trị, mọi kiểu `Ord` (`int`, `float`, `str`, `char`). Với `float`, NaN không được xử lý riêng.

### `max`

```dg
fn max[T: Ord](a: T, b: T) -> T
```

Lớn hơn trong hai giá trị (`T: Ord`).

### `clamp`

```dg
fn clamp[T: Ord](x: T, lo: T, hi: T) -> T
```

Kẹp `x` vào đoạn `[lo, hi]`; `lo > hi` gây panic.

### `gcd`

```dg
fn gcd(a: int, b: int) -> int
```

Ước chung lớn nhất, luôn `>= 0`; `gcd(0, 0)` là 0. `abs` panic với `int` nhỏ nhất.
