<?php
// 実在のファイルに書きかけの入力を挿し込む。引数: コーパス 出力先 1プロジェクトあたりの件数
[$_, $corpus, $out, $per] = $argv; mt_srand(20261223);
$body = [
 'arrow'=>'$zzRecv->', 'arrow_part'=>'$zzRecv->fo', 'call_open'=>'$zzRecv->foo(', 'chain'=>'$zzRecv->foo()->',
 'static'=>'ZzRecv::', 'new'=>'new ', 'assign'=>'$x = ', 'if_arrow'=>'if ($zzRecv->', 'if_open'=>'if ($a) {',
 'foreach'=>'foreach ($a as ', 'nested'=>'return $zzRecv->foo([\'k\' => ', 'closure'=>'$f = function ($q) { $zzRecv->',
 'quote'=>'$x = \'abc', 'eof'=>'$zzRecv->',
];
$member = ['m_function'=>'public function ', 'm_modifier'=>'private ', 'm_attr'=>'#[', 'm_param'=>'public function foo(Req'];
@mkdir("$out/base",0777,true); @mkdir("$out/mut",0777,true);
$man = fopen("$out/manifest.tsv",'w'); $id=0;
foreach (['laravel','symfony'] as $p) {
  $files=[]; foreach (new RecursiveIteratorIterator(new RecursiveDirectoryIterator("$corpus/$p",FilesystemIterator::SKIP_DOTS)) as $f)
    if ($f->getExtension()==='php' && $f->getSize()>1500 && $f->getSize()<80000) $files[]=$f->getPathname();
  sort($files); mt_srand(20261223); shuffle($files); $n=0;
  foreach ($files as $file) {
    if ($n>=$per) break;
    $src=file_get_contents($file); if (!mb_check_encoding($src,'UTF-8')) continue;
    try { $t=PhpToken::tokenize($src, TOKEN_PARSE); } catch (Throwable) { continue; }
    $stack=[]; $paren=0; $pend=null; $bodies=[]; $members=[];
    foreach ($t as $i=>$k) {
      $x=$k->id<256||$k->is([T_CURLY_OPEN,T_DOLLAR_OPEN_CURLY_BRACES])?$k->text:''; $top=end($stack)?:null;
      if ($k->is([T_CLASS,T_TRAIT,T_INTERFACE,T_ENUM]) && !($i&&$t[$i-1]->is(T_DOUBLE_COLON))) $pend='class';
      elseif ($k->is(T_FUNCTION) && $top && $top[0]==='class') $pend='method';
      elseif ($x==='('||$x==='[') $paren++;
      elseif ($x===')'||$x===']') $paren--;
      elseif ($k->is(T_ATTRIBUTE)) $paren++;
      elseif ($x==='{'||$k->is([T_CURLY_OPEN,T_DOLLAR_OPEN_CURLY_BRACES])) {
        $kind=$pend ?? (($top && in_array($top[0],['method','inner']))?'inner':'other'); if ($x!=='{') $kind='other';
        $stack[]=[$kind,$paren]; $pend=null;
      } elseif ($x==='}') { $o=array_pop($stack); $top=end($stack)?:null; if ($o[0]==='method'&&$top&&$top[0]==='class') $members[]=$k->pos+1; }
      elseif ($x===';') { if ($pend==='method') $pend=null;
        if ($top && in_array($top[0],['method','inner']) && $top[1]===$paren) $bodies[]=$k->pos+1; }
    }
    if (count($bodies)<3 || count($members)<2) continue;
    $b=$bodies[mt_rand(0,count($bodies)-2)]; $m=$members[mt_rand(0,count($members)-2)];
    $n++; $id++; copy($file,"$out/base/$id.php");
    foreach ($body+$member as $name=>$ins) {
      $pos=isset($member[$name])?$m:$b; $text="\n        ".$ins;
      file_put_contents("$out/mut/{$id}__$name.php", substr($src,0,$pos).$text.($name==='eof'?'':substr($src,$pos)));
      fwrite($man,"$id\t$name\t$pos\t".strlen($text)."\t$p\n");
    }
  }
}
echo "$id files\n";
