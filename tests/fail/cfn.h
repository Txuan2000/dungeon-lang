typedef int (*BinOp)(int, int);
typedef struct Ops { BinOp add; } Ops;
Ops get_ops(void);
