# Reverse proxies

You don't need a proxy: halOS can get its own certificate, see [HTTPS and the network](network.md). If you already run one, such as Caddy, nginx or Traefik, it can stand in front of halOS.

## Tell halOS about it

Under **Settings**, **Reverse proxy**, halos_admin enters the address your proxy connects from. Only halos_admin can change this. halOS then believes what it says: who the visitor is, whether they used HTTPS and which name they opened. Without this, halOS treats every visitor who comes through the proxy as far away, and counts wrong passwords against the proxy's address.

List only your proxy. Whoever is at a listed address can claim to be anybody. After you save, open that page through the proxy: it says who halOS takes you for.

The proxy needs a name of its own, such as `ai.example.org`. A folder such as `example.org/halos` doesn't work.

In the examples, `192.168.1.20` is halOS.

## Caddy

```
ai.example.org {
    reverse_proxy 192.168.1.20:80
}
```

Caddy sends the right headers and passes replies on as they are written.

## nginx

```
server {
    listen 443 ssl;
    server_name ai.example.org;
    ssl_certificate     /etc/nginx/ai.example.org.crt;
    ssl_certificate_key /etc/nginx/ai.example.org.key;

    # Chats with pictures and backups are large, and a long reply takes a while.
    client_max_body_size 0;
    proxy_read_timeout 1h;
    proxy_send_timeout 1h;

    location / {
        proxy_pass http://192.168.1.20:80;
        proxy_http_version 1.1;
        proxy_set_header Host              $http_host;
        proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-Host  $http_host;
    }
}
```

halOS asks nginx not to hold back replies that are still being written, so they appear word by word.

## Traefik

In a file that Traefik reads its configuration from:

```yaml
http:
  routers:
    halos:
      rule: Host(`ai.example.org`)
      service: halos
      tls: {}
  services:
    halos:
      loadBalancer:
        servers:
          - url: http://192.168.1.20:80
```

Traefik sends the headers itself. Since version 3 it gives up on a request that takes more than a minute to arrive, so raise `respondingTimeouts.readTimeout` on its entry point if you upload large files.

## Passkeys

Enter the proxy's `https://` address in the same dialog, and passkeys work there. If halOS has its own HTTPS too, passkeys are for that name.

## Other things to know

- halOS reads either the `X-Forwarded-For`, `-Proto` and `-Host` headers or the `Forwarded` header, as you choose. It doesn't read `X-Real-IP`.
- With several proxies in a row, list each of them.
- If the proxy runs in a container, halOS sees the address of the computer it runs on, or of the container network's way out. The page under **Settings**, **Reverse proxy** shows which.
- A service such as a tunnel or a CDN in front of your proxy is a proxy too. Set your own proxy to pass its visitor's address on, or list that service's addresses as well.
- Lead and worker machines talk to each other directly, not through a proxy.
