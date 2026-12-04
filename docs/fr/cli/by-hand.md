---
title: Paquets à la main
description: Transporter les paquets Barking sous forme de fichiers, sur une clé USB, par e-mail ou autrement, sans relais, et récupérer les accusés de réception.
---

Un paquet n'a pas besoin de relais. Chacun forme un fichier autonome : la ligne de commande l'écrit, vous le transportez comme bon vous semble, et le client du destinataire le lit. Cela fonctionne sans aucun réseau, ou en complément des relais.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

<!-- figure: by-hand -->

## Ce qu'est un fichier de paquet

- **Un paquet, un fichier.** Le nom est l'identifiant du paquet en hexadécimal, suivi de `.pkt`, par exemple `7d14b0e7649779f42ecfd85dc9e30ff7.pkt`.
- **Des tailles fixes.** Un fichier fait 245 octets, 1 Kio ou 16 Kio. La taille indique laquelle a servi, pas la longueur du texte.
- **Ce qu'il laisse voir.** Un en-tête en clair de 40 octets : nature (message ou accusé de réception), taille, nombre de sauts, identifiant de paquet, expiration et boîte aux lettres. Le reste est chiffré. L'identité de l'expéditeur ne figure pas dans le fichier.
- **Une durée de vie.** Un paquet expire 7 jours après avoir été scellé. Transportez-le avant.

Quiconque manipule les fichiers (un coursier, un fournisseur de messagerie, la personne qui trouve la clé USB) voit ce qu'un relais verrait dans l'en-tête. Le chemin suivi peut en dire plus que les fichiers eux-mêmes : l'expéditeur et le destinataire d'un e-mail, par exemple, sont visibles des fournisseurs de messagerie.

## Un aller-retour

1. **Écrivez les paquets.** Les commandes qui produisent des paquets prennent `--out <dossier>` :

   ```sh
   barking send bob "Meeting moved to Thursday." --out usb/to-bob
   ```

   Il en va de même pour `add`, `invite`, `accept` et `link accept --packets`.

2. **Transportez le dossier.** Une clé USB, une pièce jointe, un partage de fichiers : tout ce qui livre les fichiers sans les modifier.

3. **Le destinataire les lit et écrit les accusés de réception.**

   ```sh
   barking receive usb/to-bob/*.pkt --out usb/to-alice
   ```

   Chaque message s'affiche avec une ligne `receipt: <fichier>`. Lire deux fois le même fichier est sans conséquence : la seconde fois, la ligne indique `duplicate`.

4. **Rapportez les accusés, et lisez-les.**

   ```sh
   barking receive usb/to-alice/*.pkt
   ```

   Chaque accusé affiche `delivered ✓`, et `barking messages` montre le message comme `delivered`.

## Renvoyer ce qui n'est pas arrivé

Les paquets restent dans la file d'envoi jusqu'au retour de leur accusé de réception ou jusqu'à leur expiration. Pour les réécrire tous :

```sh
barking outbox --out usb/resend
```

```text
usb/resend/50f7cb0160052f68d401dbbed5150fcd.pkt
...
4 packets pending
```

La file contient aussi des paquets qui n'attendent pas d'accusé, comme les accusés que vous devez à vos contacts, et les paquets que `accept`, `refuse`, `block` ou `link accept` y ont laissés. `outbox` les écrit tous. Envoyer deux fois un paquet ne fait pas de mal : le destinataire ignore la copie.

## Mêler fichiers et relais

Chaque paquet que vous écrivez avec `--out` se trouve aussi dans la file d'envoi. Si vous lancez `barking sync` pendant qu'il y attend, le client le dépose aussi sur les relais. C'est pratique pour essayer les deux chemins, mais si un paquet ne doit jamais passer par un relais, ne synchronisez pas avant que son accusé soit revenu à la main. Une fois l'accusé lu, le paquet quitte la file.

L'inverse fonctionne aussi : les paquets récupérés par `sync` et ceux lus depuis des fichiers passent par le même traitement. Une conversation peut utiliser les deux.

## Pour la suite

- [Messages](messages.md), pour `send`, `receive` et `outbox` en détail.
- [Votre première conversation](first-conversation.md), pour un échange complet par fichiers.
