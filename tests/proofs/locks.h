static void another_thread_acts(void);
int pthread_mutex_init(pthread_mutex_t* m, const pthread_mutexattr_t* a) { (void)a; *(int*)m = 0; return 0; }
int pthread_mutex_destroy(pthread_mutex_t* m) { PROVE(*(int*)m == 0, "a held mutex is not destroyed"); return 0; }
int pthread_mutex_lock(pthread_mutex_t* m) { PROVE(*(int*)m == 0, "a thread never locks twice"); *(int*)m = 1; return 0; }
int pthread_mutex_unlock(pthread_mutex_t* m) { PROVE(*(int*)m == 1, "only a held mutex is unlocked"); *(int*)m = 0; return 0; }
int pthread_cond_init(pthread_cond_t* c, const pthread_condattr_t* a) { (void)c; (void)a; return 0; }
int pthread_cond_destroy(pthread_cond_t* c) { (void)c; return 0; }
int pthread_cond_signal(pthread_cond_t* c) { (void)c; return 0; }
int pthread_cond_broadcast(pthread_cond_t* c) { (void)c; return 0; }
int pthread_cond_wait(pthread_cond_t* c, pthread_mutex_t* m) {
    (void)c;
    pthread_mutex_unlock(m);
    another_thread_acts();
    pthread_mutex_lock(m);
    return 0;
}
