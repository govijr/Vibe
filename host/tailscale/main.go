// vibe-tailnet gives Vibe Host a private HTTPS address on the user's tailnet.
package main

import (
	"flag"
	"fmt"
	"log"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"syscall"
	"time"

	"tailscale.com/tsnet"
)

func main() {
	port := flag.Int("port", 47821, "Vibe Host loopback port")
	dir := flag.String("state", "", "Private Tailscale state directory")
	name := flag.String("hostname", "vibe", "Tailnet device name")
	parent := flag.Int("parent", 0, "Exit when the Vibe Host process exits")
	flag.Parse()
	if *parent > 0 {
		go func() {
			for range time.Tick(time.Second) {
				if err := syscall.Kill(*parent, 0); err == syscall.ESRCH {
					os.Exit(0)
				}
			}
		}()
	}
	if *port < 1 || *port > 65535 || *dir == "" || flag.NArg() != 0 {
		log.Fatal("Specify a valid port and a private state directory")
	}
	node := &tsnet.Server{Dir: *dir, Hostname: *name, UserLogf: log.Printf}
	defer node.Close()
	listener, err := node.ListenTLS("tcp", ":443")
	if err != nil {
		log.Fatal(err)
	}
	target := &url.URL{Scheme: "http", Host: fmt.Sprintf("127.0.0.1:%d", *port)}
	proxy := &httputil.ReverseProxy{Rewrite: func(request *httputil.ProxyRequest) {
		request.SetURL(target)
	}}
	routes := http.NewServeMux()
	routes.Handle("/v1/", proxy)
	server := &http.Server{
		Handler: routes, ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout: 15 * time.Second, IdleTimeout: 30 * time.Second,
	}
	log.Printf("Vibe Host HTTPS is listening on your tailnet as %s", *name)
	log.Fatal(server.Serve(listener))
}
