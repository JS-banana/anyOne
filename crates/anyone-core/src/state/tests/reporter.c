#include <stdio.h>
#include <string.h>
#include <signal.h>
#include <sys/wait.h>
#include <unistd.h>
#include <stdlib.h>
int main(int argc, char** argv) {
    if (argc>1 && !strcmp(argv[1],"exec")) {
        sleep(2);
        return 0;
    }
    setvbuf(stdout,NULL,_IONBF,0);
    const char *app=strstr(argv[0],"claude")?"claude-code":"codex";
    if(argc>1 && !strcmp(argv[1],"wrong")) app="claude-code";
    if (argc>1 && !strcmp(argv[1],"early")) {
        printf("\033]2;early tool title\007");
        usleep(600000);
    }
    if (argc==4 && !strcmp(argv[3],"quiet"))
        printf("\033]2;replaced\007");
    else printf("\033]7501;state=working:app=%s\007",app);
    if (argc>1 && (!strcmp(argv[1],"held") || !strcmp(argv[1],"wrong"))) {
        printf("\033]2;%s\007",argv[2]);
        usleep(800000);
        return 0;
    }
    char input[64];
    while (fgets(input,sizeof(input),stdin)) {
        switch (input[0]) {
        case 'q': return 0;
        case 't':
            printf("\033]0;temporary title\007\033]7501;state=done:app=%s\007",app);
            break;
        case 'c':
            printf("\033]7501;state=clear\007");
            // pi 1.10 re-sends its previous OSC 0 just after clear.
            usleep(5000);
            printf("\033]0;temporary title\007");
            return 0;
        case 'm':
            printf("\033]7501;state=working:app=pi\007\033]7501;state=working:app=codex\007"
                   "\033]7501;state=done:app=pi\007\033]7501;state=clear\007");
            break;
        case 'e':
            printf("\033]7501;state=working:app=codex\007");
            execlp("codex","codex","-m","gpt-6.2-astra","quiet",(char*)0);
            return 3;
        case 's': raise(SIGTSTP);printf("\033]7501;state=working:app=%s\007",app);break;
        case 'p': printf("\033]7501;state=blocked:kind=permission:app=%s\007",app);break;
        case 'd': printf("\033]7501;state=done:app=%s\007",app);break;
        case 'w': printf("\033]7501;state=working:app=%s\007",app);break;
        case 'f': {
            // Keep the fork visible through a foreground check before
            // it becomes an identifiable one-shot command.
            pid_t child = fork();
            if (child < 0) return 4;
            if (!child) {
                usleep(950000);
                if (!freopen("result","w",stdout)) _exit(5);
                execlp("codex","codex","exec","child",(char*)0);
                _exit(6);
            }
            printf("\033]7501;state=working:app=%s\007",app);
            waitpid(child, NULL, 0);
            break;
        }
        case 'a': system("codex exec child > result");break;
        }
    }
    return 0;
}
